//! The data store, behaviour by behaviour of
//! `write-registration-and-blobs.md` §6, and end to end through the
//! operation.

use std::path::{Path, PathBuf};

use super::{DataStore, DataStoreOptions, record_name, record_path};
use crate::content::value::{BinaryValue, read_binary_content, read_binary_value};
use crate::sha256::{Sha256, lower_hex};
use crate::store::Repository;
use crate::writer::content_edit::fixture::{operations, writer};
use crate::writer::content_edit::operation_tests::{
    Scratch, assert_changed_binary_refused, set_binary_file, write_edit_fixture,
};
use crate::writer::content_edit::problem::EditProblem;
use crate::writer::content_edit::tree::binary::write_binary_value;
use crate::writer::content_edit::{EditError, EditOptions, PreparedEdit, apply_edit, plan_edit};

fn content(length: usize) -> Vec<u8> {
    (0..length).map(|index| (index % 251) as u8).collect()
}

fn sha256(bytes: &[u8]) -> String {
    let mut sha = Sha256::new();
    sha.update(bytes);
    lower_hex(&sha.finish())
}

fn data_store(root: &Path, min_record_length: u32, length_in_id: bool) -> DataStore {
    DataStore::open(
        &DataStoreOptions {
            directory: root.to_owned(),
            min_record_length,
            length_in_id,
        },
        &[],
    )
    .unwrap()
    .writing()
}

/// Every file below `root`, relative.
fn files_below(root: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, directory: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if std::fs::symlink_metadata(&path).unwrap().is_dir() {
                walk(root, &path, found);
            } else {
                found.push(path.strip_prefix(root).unwrap().to_owned());
            }
        }
    }
    let mut found = Vec::new();
    walk(root, root, &mut found);
    found.sort();
    found
}

fn refused_rule(error: &EditError) -> (&'static str, String) {
    let EditError::Refused { problem, .. } = error else {
        panic!("not a refusal: {error}");
    };
    let EditProblem::Refused { rule, details, .. } = problem else {
        panic!("not a rule refusal: {problem:?}");
    };
    (rule, details.clone())
}

#[test]
fn each_length_class_lands_where_oak_puts_it() {
    let scratch = Scratch::new("data-store-classes");
    let store = data_store(&scratch.0, 20_000, true);
    let mut writer = writer();
    let mut written = Vec::new();
    for length in [0usize, 16_511, 16_512, 20_000, 20_001, 300_000] {
        let bytes = content(length);
        let stored = write_binary_value(&mut writer, bytes.as_slice(), Some(&store)).unwrap();
        assert_eq!(stored.length, length as u64);
        assert_eq!(stored.crc32, crate::checksum::crc32(&bytes));
        written.push((bytes, stored));
    }
    let segments = writer.finish().unwrap();
    for (bytes, stored) in &written {
        let value = read_binary_value(&segments, stored.record).unwrap();
        match bytes.len() {
            // Below the segment writer's inline threshold: a value record.
            0 | 16_511 => {
                assert!(matches!(value, BinaryValue::Inline { .. }));
                assert_eq!(stored.blob_identifier, None);
                assert_eq!(
                    &read_binary_content(&segments, stored.record).unwrap(),
                    bytes
                );
            }
            // Up to the minimum record length: an in-memory id, no file.
            16_512 | 20_000 => {
                let expected = format!("0x{}#{}", lower_hex(bytes), bytes.len());
                assert_eq!(stored.blob_identifier.as_deref(), Some(expected.as_str()));
                let BinaryValue::External { blob_identifier } = value else {
                    panic!("an in-memory id is an external blob id record");
                };
                assert_eq!(blob_identifier, expected);
            }
            // Above it: a record at its SHA-256 path.
            _ => {
                let name = sha256(bytes);
                let expected = format!("{name}#{}", bytes.len());
                assert_eq!(stored.blob_identifier.as_deref(), Some(expected.as_str()));
                let BinaryValue::External { blob_identifier } = value else {
                    panic!("a record id is an external blob id record");
                };
                assert_eq!(blob_identifier, expected);
                let path = scratch
                    .0
                    .join(&name[0..2])
                    .join(&name[2..4])
                    .join(&name[4..6])
                    .join(&name);
                assert_eq!(&std::fs::read(path).unwrap(), bytes);
            }
        }
    }
    // Two records, and no temporary file left in the root.
    assert_eq!(
        files_below(&scratch.0).len(),
        2,
        "{:?}",
        files_below(&scratch.0)
    );
}

#[test]
fn the_default_minimum_sends_every_large_binary_to_a_record_and_can_drop_the_length() {
    let scratch = Scratch::new("data-store-default");
    let store = data_store(&scratch.0, super::DEFAULT_MIN_RECORD_LENGTH, false);
    let bytes = content(16_512);
    let mut writer = writer();
    let stored = write_binary_value(&mut writer, bytes.as_slice(), Some(&store)).unwrap();
    assert_eq!(stored.blob_identifier, Some(sha256(&bytes)));
}

#[test]
fn an_existing_record_is_kept_touched_and_length_checked() {
    let scratch = Scratch::new("data-store-existing");
    let store = data_store(&scratch.0, 4096, true);
    let bytes = content(50_000);
    let name = sha256(&bytes);
    let path = record_path(&scratch.0, &name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let mut writer = writer();
    let stored = write_binary_value(&mut writer, bytes.as_slice(), Some(&store)).unwrap();
    assert_eq!(stored.blob_identifier, Some(format!("{name}#50000")));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert!(
        modified > std::time::SystemTime::now(),
        "the record was touched ahead"
    );
    assert_eq!(files_below(&scratch.0).len(), 1, "no temporary file left");

    // Another length at the same name is Oak's "SHA-256 collision".
    std::fs::write(&path, b"short").unwrap();
    let error = write_binary_value(&mut writer, bytes.as_slice(), Some(&store))
        .expect_err("a collision was accepted");
    assert!(error.to_string().contains("SHA-256 collision"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), b"short", "never overwritten");
}

#[cfg(unix)]
#[test]
fn a_link_inside_the_root_is_never_followed() {
    let scratch = Scratch::new("data-store-link");
    let root = scratch.0.join("root");
    let outside = scratch.0.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let bytes = content(30_000);
    let name = sha256(&bytes);
    std::os::unix::fs::symlink(&outside, root.join(&name[0..2])).unwrap();
    let store = data_store(&root, 4096, true);
    let mut writer = writer();
    let error = write_binary_value(&mut writer, bytes.as_slice(), Some(&store))
        .expect_err("a linked directory was followed");
    assert!(error.to_string().contains("follows no link"), "{error}");
    assert!(files_below(&outside).is_empty(), "nothing written outside");
    // Only the link itself remains in the root.
    assert_eq!(files_below(&root), [PathBuf::from(&name[0..2])]);
}

#[test]
fn hashing_only_computes_the_id_and_writes_nothing() {
    let scratch = Scratch::new("data-store-hash-only");
    let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[]).unwrap();
    let bytes = content(70_000);
    let mut writer = writer();
    let stored = write_binary_value(&mut writer, bytes.as_slice(), Some(&store)).unwrap();
    assert_eq!(
        stored.blob_identifier,
        Some(format!("{}#70000", sha256(&bytes)))
    );
    assert_eq!(files_below(&scratch.0), Vec::<std::path::PathBuf>::new());
}

#[test]
fn the_configuration_is_checked_against_the_store() {
    let scratch = Scratch::new("data-store-configuration");
    let refused = |options: DataStoreOptions| {
        refused_rule(&DataStore::open(&options, &[]).expect_err("accepted")).1
    };
    let mut options = DataStoreOptions::new(scratch.0.join("missing"));
    assert!(refused(options.clone()).contains("--data-store"));
    std::fs::write(scratch.0.join("file"), b"").unwrap();
    options.directory = scratch.0.join("file");
    assert!(refused(options.clone()).contains("not a directory"));
    options.directory = scratch.0.clone();
    options.min_record_length = u32::MAX;
    assert!(refused(options.clone()).contains("Java"));

    let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[]).unwrap();
    let name = "a".repeat(64);
    let with_length = [format!("{name}#100")];
    // A store whose ids carry no length, against the default form.
    let error = store
        .check_existing(std::slice::from_ref(&name), "here")
        .expect_err("a mismatched id form was accepted");
    assert!(refused_rule(&error).1.contains("--data-store-length-in-id"));
    // A directory without any of the store's records: not its data store.
    let error = store
        .check_existing(&with_length, "here")
        .expect_err("a foreign directory was accepted");
    assert!(refused_rule(&error).1.contains("cloud data store"));
    let path = record_path(&scratch.0, &name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"").unwrap();
    store.check_existing(&with_length, "here").unwrap();
    // In-memory ids name no file.
    store
        .check_existing(&["0x00#1".to_owned()], "here")
        .unwrap();
    assert_eq!(record_name("0x00#1"), None);
    assert_eq!(record_name("../../etc#1"), None);
    assert_eq!(
        record_name(&format!("{}#7", "b".repeat(40))).map(str::len),
        Some(40)
    );
}

/// A batch line setting `property` of `/content/page` from `file`.
fn set_binary(property: &str, file: &Path) -> String {
    format!(
        r#"{{"op":"set","path":"/content/page","property":"{property}","value":{{"type":"Binary","value":{{"file":"{}"}}}}}}"#,
        file.display()
    )
}

#[test]
fn a_batch_writes_its_records_and_a_store_with_references_then_needs_the_data_store() {
    let scratch = Scratch::new("data-store-operation");
    let store = scratch.0.join("store");
    let data_store = scratch.0.join("datastore");
    std::fs::create_dir_all(&data_store).unwrap();
    write_edit_fixture(&store);
    let bytes = content(100_000);
    let file = scratch.0.join("data.bin");
    std::fs::write(&file, &bytes).unwrap();
    let with_data_store = EditOptions {
        data_store: Some(DataStoreOptions::new(&data_store)),
        ..EditOptions::default()
    };
    let identifier = format!("{}#100000", sha256(&bytes));

    // The dry run names the id and writes nothing.
    let plan = plan_edit(
        &store,
        &operations(&[&set_binary("data", &file)]),
        &with_data_store,
    )
    .unwrap();
    assert_eq!(
        plan.staged.binaries[0].blob_identifier.as_deref(),
        Some(identifier.as_str())
    );
    assert!(!plan.external_blob_store);
    assert_eq!(files_below(&data_store), Vec::<std::path::PathBuf>::new());

    let outcome = apply_edit(
        &store,
        operations(&[&set_binary("data", &file)]),
        with_data_store.clone(),
    )
    .unwrap();
    assert!(outcome.moved_the_head());
    assert_eq!(files_below(&data_store).len(), 1);
    let repository = Repository::open(&store).unwrap();
    let page = repository.node_at_path("/content/page").unwrap().unwrap();
    let values = format!("{:?}", page.property("data").unwrap().unwrap().values);
    assert!(values.contains(&identifier), "{values}");
    assert!(super::super::uses_external_blob_store(
        repository.archives()
    ));
    drop(repository);

    // Now the archives show an external blob store: without the data
    // store, a new binary is refused, naming the option.
    let error = apply_edit(
        &store,
        operations(&[&set_binary("other", &file)]),
        EditOptions::default(),
    )
    .expect_err("a new binary was accepted without the data store");
    let (rule, details) = refused_rule(&error);
    assert_eq!(rule, "R-external-blob-store");
    assert!(details.contains("--data-store"), "{details}");
    // The wrong id form, or a directory that is not the store's, too.
    let error = plan_edit(
        &store,
        &operations(&[&set_binary("other", &file)]),
        &EditOptions {
            data_store: Some(DataStoreOptions {
                length_in_id: false,
                ..DataStoreOptions::new(&data_store)
            }),
            ..EditOptions::default()
        },
    )
    .expect_err("a mismatched id form was accepted");
    assert!(refused_rule(&error).1.contains("length"));
    let elsewhere = scratch.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let error = plan_edit(
        &store,
        &operations(&[&set_binary("other", &file)]),
        &EditOptions {
            data_store: Some(DataStoreOptions::new(&elsewhere)),
            ..EditOptions::default()
        },
    )
    .expect_err("a foreign directory was accepted");
    assert!(refused_rule(&error).1.contains("cloud data store"));
    // With it, the same content reuses its record.
    apply_edit(
        &store,
        operations(&[&set_binary("other", &file)]),
        with_data_store,
    )
    .unwrap();
    assert_eq!(files_below(&data_store).len(), 1);
}

/// `DataStoreBlobStore.updateTracker`: with the store in Oak's layout
/// (`<home>/segmentstore`) beside a tracker directory (`<home>/blobids`)
/// and a repository id, a batch adds its records' ids — not the in-memory
/// `0x` ones — as one closed generation `blob-<id>.<millis>.gen`, one id
/// per line; the dry run writes nothing.
#[test]
fn a_batch_appends_its_record_ids_to_the_blob_id_tracker() {
    let scratch = Scratch::new("blob-id-tracker");
    let home = scratch.0.join("repository");
    let store = home.join("segmentstore");
    let tracker = home.join("blobids");
    let data_store = home.join("datastore");
    std::fs::create_dir_all(&tracker).unwrap();
    std::fs::create_dir_all(&data_store).unwrap();
    let repository = "4c7e1d2a-0b9f-4a55-9c1e-2f6d8a3b5e70";
    let pages = crate::writer::content_edit::fixture::Node::typed("nt:unstructured").child(
        "page",
        crate::writer::content_edit::fixture::Node::typed("nt:unstructured"),
    );
    crate::writer::content_edit::fixture::disk_store(
        &store,
        &crate::writer::content_edit::fixture::standard_types(),
        vec![
            (
                ":clusterConfig",
                crate::writer::content_edit::fixture::Node::default()
                    .string(":clusterId", repository),
            ),
            ("content", pages),
        ],
    );
    let (record, inline) = (content(30_000), content(17_000));
    let (record_file, inline_file) = (scratch.0.join("record.bin"), scratch.0.join("inline.bin"));
    std::fs::write(&record_file, &record).unwrap();
    std::fs::write(&inline_file, &inline).unwrap();
    let options = EditOptions {
        data_store: Some(DataStoreOptions {
            min_record_length: 20_000,
            ..DataStoreOptions::new(&data_store)
        }),
        ..EditOptions::default()
    };
    let lines = [
        set_binary("record", &record_file),
        set_binary("inline", &inline_file),
    ];
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    plan_edit(&store, &operations(&lines), &options).unwrap();
    assert_eq!(files_below(&tracker), Vec::<std::path::PathBuf>::new());

    apply_edit(&store, operations(&lines), options).unwrap();
    let generations = files_below(&tracker);
    assert_eq!(generations.len(), 1, "{generations:?}");
    let name = generations[0].to_string_lossy().into_owned();
    let millis = name
        .strip_prefix(&format!("blob-{repository}."))
        .and_then(|rest| rest.strip_suffix(".gen"))
        .unwrap_or_else(|| panic!("{name} is not a closed generation"));
    assert!(millis.parse::<i64>().is_ok(), "{name}");
    assert_eq!(
        std::fs::read_to_string(tracker.join(&generations[0])).unwrap(),
        format!("{}#30000\n", sha256(&record))
    );
}

/// A store in Oak's layout with a tracker and a data store: the segment
/// store, the tracker directory and the data store.
fn tracked_store(scratch: &Scratch) -> (PathBuf, PathBuf, PathBuf) {
    use crate::writer::content_edit::fixture::{Node, disk_store, standard_types};
    let home = scratch.0.join("repository");
    let (store, tracker, data_store) = (
        home.join("segmentstore"),
        home.join("blobids"),
        home.join("datastore"),
    );
    std::fs::create_dir_all(&tracker).unwrap();
    std::fs::create_dir_all(&data_store).unwrap();
    disk_store(
        &store,
        &standard_types(),
        vec![
            (
                ":clusterConfig",
                Node::default().string(":clusterId", "4c7e1d2a-0b9f-4a55-9c1e-2f6d8a3b5e70"),
            ),
            (
                "content",
                Node::typed("nt:unstructured").child("page", Node::typed("nt:unstructured")),
            ),
        ],
    );
    (store, tracker, data_store)
}

/// The tracker's lines, every generation in name order.
fn tracked_lines(tracker: &Path) -> Vec<String> {
    files_below(tracker)
        .iter()
        .flat_map(|generation| {
            std::fs::read_to_string(tracker.join(generation))
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn equal_segment_content_still_obeys_the_data_store_threshold_and_tracker() {
    let scratch = Scratch::new("binary-storage-policy");
    let (store, tracker, data_store) = tracked_store(&scratch);
    let options = EditOptions {
        data_store: Some(DataStoreOptions::new(&data_store)),
        ..EditOptions::default()
    };
    let small = scratch.0.join("small.bin");
    let large = scratch.0.join("large.bin");
    std::fs::write(&small, content(16_511)).unwrap();
    std::fs::write(&large, content(16_512)).unwrap();
    let batch = vec![
        set_binary_file("/content/page", "small", &small),
        set_binary_file("/content/page", "large", &large),
    ];
    let initial = apply_edit(&store, batch.clone(), EditOptions::default()).unwrap();
    assert_eq!(initial.staged.binaries.len(), 2);
    let changed = apply_edit(&store, batch.clone(), options).unwrap();
    assert!(changed.moved_the_head());
    let identifier = format!("{}#16512", sha256(&content(16_512)));
    assert_eq!(changed.staged.binaries.len(), 1);
    let written = &changed.staged.binaries[0];
    assert_eq!(written.property, "large");
    assert_eq!(written.blob_identifier.as_ref(), Some(&identifier));
    assert_eq!(tracked_lines(&tracker), [identifier]);

    let error = plan_edit(&store, &batch[..1], &EditOptions::default())
        .expect_err("a retry must still require the configured data store");
    assert_eq!(refused_rule(&error).0, "R-external-blob-store");
}

/// `ValueFactory.createBinary` writes a binary of at least 16 512 bytes to
/// the data store, and `writeBlob` hands its id to the tracker, when the
/// value is created — not when the session saves. A value the same save
/// replaces leaves its record and its tracker line, in creation order; a
/// batch whose save changes nothing leaves them too.
#[test]
fn every_created_binary_leaves_its_record_and_tracker_line() {
    let scratch = Scratch::new("created-binaries");
    let (store, tracker, data_store) = tracked_store(&scratch);
    let (first, second) = (content(20_000), content(16_512));
    let (first_file, second_file) = (scratch.0.join("a.bin"), scratch.0.join("b.bin"));
    std::fs::write(&first_file, &first).unwrap();
    std::fs::write(&second_file, &second).unwrap();
    let options = EditOptions {
        data_store: Some(DataStoreOptions::new(&data_store)),
        ..EditOptions::default()
    };
    let replaced = [set_binary("p", &first_file), set_binary("p", &second_file)];
    let replaced: Vec<&str> = replaced.iter().map(String::as_str).collect();
    let planned = plan_edit(&store, &operations(&replaced), &options).unwrap();
    let (first_id, second_id) = (
        format!("{}#20000", sha256(&first)),
        format!("{}#16512", sha256(&second)),
    );
    assert_eq!(
        planned.staged.created_binaries,
        [first_id.clone(), second_id.clone()]
    );
    assert!(
        files_below(&data_store).is_empty(),
        "the dry run writes no record"
    );

    apply_edit(&store, operations(&replaced), options.clone()).unwrap();
    let records = |data_store: &Path| {
        files_below(data_store)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        records(&data_store),
        [sha256(&first), sha256(&second)].into_iter().collect()
    );
    assert_eq!(
        tracked_lines(&tracker),
        [first_id.clone(), second_id.clone()]
    );

    // Set and removed in one save: no commit, the record and line kept.
    let third = content(40_000);
    let third_file = scratch.0.join("c.bin");
    std::fs::write(&third_file, &third).unwrap();
    let transient = [
        set_binary("q", &third_file),
        r#"{"op":"remove-property","path":"/content/page","property":"q"}"#.to_owned(),
    ];
    let transient: Vec<&str> = transient.iter().map(String::as_str).collect();
    let outcome = apply_edit(&store, operations(&transient), options).unwrap();
    assert!(!outcome.moved_the_head());
    assert!(records(&data_store).contains(&sha256(&third)));
    assert_eq!(
        tracked_lines(&tracker),
        [first_id, second_id, format!("{}#40000", sha256(&third))]
    );
}

/// The apply creates exactly the binaries the confirmed plan showed: a
/// file that changed between the plan under the lock and the write is
/// refused before the head moves.
#[test]
fn binaries_created_under_the_lock_other_than_the_plans_are_refused() {
    let scratch = Scratch::new("created-binaries-changed");
    let (store, tracker, data_store) = tracked_store(&scratch);
    let file = scratch.0.join("a.bin");
    let mut bytes = content(300_000);
    std::fs::write(&file, &bytes).unwrap();
    let options = EditOptions {
        data_store: Some(DataStoreOptions::new(&data_store)),
        auto_version: false,
        ..EditOptions::default()
    };
    let prepared = PreparedEdit::prepare(
        &store,
        vec![set_binary_file("/content/page", "p", &file)],
        options,
    )
    .unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&file, bytes).unwrap();
    assert_changed_binary_refused(prepared, &file);
    assert_eq!(files_below(&data_store), Vec::<PathBuf>::new());
    assert_eq!(tracked_lines(&tracker), Vec::<String>::new());
}

#[test]
fn a_changed_test_file_stops_storage_only_writes_before_the_first_record() {
    use crate::writer::content_edit::{
        BinarySource, Condition, ContentPath, Operation, TypedProperty, TypedValue,
    };

    let scratch = Scratch::new("changed-test-file");
    let (store, tracker, data_store) = tracked_store(&scratch);
    let expected = scratch.0.join("expected.bin");
    std::fs::write(&expected, b"abc").unwrap();
    let input = scratch.0.join("new.bin");
    std::fs::write(&input, content(20_000)).unwrap();
    let path = ContentPath::parse("/content/page").unwrap();
    let batch = vec![
        Operation::Set {
            path: path.clone(),
            name: "p".to_owned(),
            property: TypedProperty::single(TypedValue::Binary(BinarySource::Inline(
                b"abc".to_vec(),
            ))),
        },
        Operation::Test {
            path: path.clone(),
            condition: Condition::PropertyEquals {
                name: "p".to_owned(),
                property: TypedProperty::single(TypedValue::Binary(BinarySource::File(
                    expected.clone(),
                ))),
            },
        },
        set_binary_file("/content/page", "p", &input),
        Operation::RemoveProperty {
            path,
            name: "p".to_owned(),
        },
    ];
    let prepared = PreparedEdit::prepare(
        &store,
        batch,
        EditOptions {
            data_store: Some(DataStoreOptions::new(&data_store)),
            ..EditOptions::default()
        },
    )
    .unwrap();
    assert!(prepared.plan().is_empty());
    assert_eq!(prepared.plan().staged.created_binaries.len(), 1);
    std::fs::write(&expected, b"abd").unwrap();
    assert_changed_binary_refused(prepared, &expected);
    assert_eq!(files_below(&data_store), Vec::<PathBuf>::new());
    assert_eq!(tracked_lines(&tracker), Vec::<String>::new());
}

#[test]
fn a_changed_file_cannot_create_an_unpublished_data_store_record() {
    let scratch = Scratch::new("changed-unpublished");
    let (store, tracker, data_store) = tracked_store(&scratch);
    let file = scratch.0.join("a.bin");
    std::fs::write(&file, content(20_000)).unwrap();
    let prepared = PreparedEdit::prepare(
        &store,
        vec![
            set_binary_file("/content/page", "p", &file),
            crate::writer::content_edit::Operation::RemoveProperty {
                path: crate::writer::content_edit::ContentPath::parse("/content/page").unwrap(),
                name: "p".to_owned(),
            },
        ],
        EditOptions {
            data_store: Some(DataStoreOptions::new(&data_store)),
            ..EditOptions::default()
        },
    )
    .unwrap();
    assert!(prepared.plan().is_empty());
    std::fs::write(&file, content(21_000)).unwrap();
    assert_changed_binary_refused(prepared, &file);
    assert_eq!(files_below(&data_store), Vec::<PathBuf>::new());
    assert_eq!(tracked_lines(&tracker), Vec::<String>::new());
}

#[cfg(unix)]
fn assert_external_reads_refuse_symlink(store: &DataStore, name: &str) {
    use super::{ExternalBlobProblem, external_content, external_length, external_source};

    assert!(matches!(
        external_content(Some(store), name),
        Err(ExternalBlobProblem::Unreadable(ref message)) if message.contains("follows no link")
    ));
    assert!(matches!(
        external_length(Some(store), name),
        Err(ExternalBlobProblem::Unreadable(ref message)) if message.contains("follows no link")
    ));
    assert!(matches!(
        external_source(Some(store), name),
        Err(ExternalBlobProblem::Unreadable(ref message)) if message.contains("follows no link")
    ));
}

#[cfg(unix)]
#[test]
fn external_reads_refuse_symlinks_at_record_or_intermediate_directories() {
    let scratch = Scratch::new("data-store-external-symlinks");
    let root = scratch.0.join("root");
    let outside = scratch.0.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let payload = content(20_000);
    let name = sha256(&payload);
    let outside_file = outside.join("secret.bin");
    std::fs::write(&outside_file, &payload).unwrap();

    // 1. Symlink at the record file itself.
    let record = record_path(&root, &name);
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside_file, &record).unwrap();
    let store = data_store(&root, 4096, false);
    assert_external_reads_refuse_symlink(&store, &name);

    // 2. Symlink at the `xx/` intermediate directory.
    let root2 = scratch.0.join("root2");
    std::fs::create_dir_all(&root2).unwrap();
    let outside_sub = outside.join(&name[2..4]).join(&name[4..6]);
    std::fs::create_dir_all(&outside_sub).unwrap();
    std::fs::write(outside_sub.join(&name), &payload).unwrap();
    std::os::unix::fs::symlink(&outside, root2.join(&name[0..2])).unwrap();
    let store2 = data_store(&root2, 4096, false);
    assert_external_reads_refuse_symlink(&store2, &name);

    // 3. Symlink at the data-store root itself.
    let real_root = scratch.0.join("real_root");
    let symlink_root = scratch.0.join("symlink_root");
    let real_record = record_path(&real_root, &name);
    std::fs::create_dir_all(real_record.parent().unwrap()).unwrap();
    std::fs::write(&real_record, &payload).unwrap();
    std::os::unix::fs::symlink(&real_root, &symlink_root).unwrap();
    let store3 = DataStore {
        root: symlink_root,
        min_record_length: 4096,
        length_in_id: false,
        has_external_references: false,
        writes: false,
        shadow: None,
    };
    assert_external_reads_refuse_symlink(&store3, &name);
}

#[cfg(unix)]
#[test]
fn shadow_directory_has_private_mode_0700() {
    use std::os::unix::fs::PermissionsExt as _;

    let scratch = Scratch::new("data-store-shadow-mode");
    let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[]).unwrap();
    let payload = content(20_000);
    let mut writer = writer();
    write_binary_value(&mut writer, payload.as_slice(), Some(&store)).unwrap();

    let shadow_root = store.shadow.as_ref().unwrap().root_dir().unwrap();
    let metadata = std::fs::symlink_metadata(&shadow_root).unwrap();
    assert!(metadata.file_type().is_dir());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
}

#[cfg(unix)]
#[test]
fn existing_record_refuses_symlinks() {
    let scratch = Scratch::new("data-store-existing-symlink");
    let outside = scratch.0.join("outside.bin");
    let payload = content(1024);
    std::fs::write(&outside, &payload).unwrap();
    let link = scratch.0.join("link.bin");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let error = super::existing_record(&link, payload.len() as u64)
        .expect_err("existing_record must refuse a symlink");
    assert!(error.to_string().contains("follows no link"), "{error}");
}

#[cfg(unix)]
#[test]
fn verified_record_reopen_rejects_swapped_file_and_symlink() {
    use std::io::Read as _;

    use super::{ExternalSource, external_source};

    let scratch = Scratch::new("verified-record-toctou");
    let root = scratch.0.join("root");
    let outside = scratch.0.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let payload = content(20_000);
    let name = sha256(&payload);
    let record = record_path(&root, &name);
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, &payload).unwrap();

    let store = data_store(&root, 4096, false);
    let ExternalSource::Record(verified) = external_source(Some(&store), &name).unwrap() else {
        panic!("expected ExternalSource::Record");
    };
    assert_eq!(
        verified.path(),
        std::fs::canonicalize(&record).unwrap().as_path()
    );
    assert_eq!(verified.len(), payload.len() as u64);

    let mut read_back = Vec::new();
    verified
        .open_verified()
        .expect("untouched record reopens")
        .read_to_end(&mut read_back)
        .unwrap();
    assert_eq!(read_back, payload);

    // 1. Replace the record file with a different regular file at the same path.
    let replacement = scratch.0.join("replacement.bin");
    std::fs::write(&replacement, &payload).unwrap();
    std::fs::rename(&replacement, &record).unwrap();
    let error = verified
        .open_verified()
        .expect_err("reopening a replaced file must fail");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(
        error.to_string().contains("changed identity"),
        "unexpected error: {error}"
    );

    // 2. Replace the record path with a symlink to an external file.
    let external = outside.join("secret.bin");
    std::fs::write(&external, &payload).unwrap();
    std::fs::remove_file(&record).unwrap();
    std::os::unix::fs::symlink(&external, &record).unwrap();
    let error = verified
        .open_verified()
        .expect_err("reopening a symlinked record path must fail");
    assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn a_versioning_trial_reads_an_external_file_staged_in_an_earlier_phase() {
    use crate::writer::content_edit::fixture::{
        GENERATION, Node, stage_with_binaries, standard_types, store,
    };
    use crate::writer::content_edit::pipeline::{NewBinaries, StagedSegments, stage};
    use crate::writer::content_edit::session::values::SessionValues;
    use crate::writer::record_writer::RecordWriter;

    let scratch = Scratch::new("version-trial-binary");
    let file = scratch.0.join("content.bin");
    std::fs::write(&file, content(20_000)).unwrap();
    let directory = scratch.0.join("datastore");
    std::fs::create_dir(&directory).unwrap();
    let data = DataStore::open(&DataStoreOptions::new(&directory), &[]).unwrap();
    let (segments, head) = store(
        &standard_types(),
        vec![("content", Node::typed("nt:unstructured"))],
    );
    let staged = StagedSegments::new(&segments);
    let first = stage_with_binaries(
        &staged,
        head,
        &[set_binary_file("/content", "data", &file)],
        NewBinaries::DataStore(&data),
    )
    .unwrap();
    assert_eq!(first.created_binaries.len(), 1);
    // A test-only segment skips automatic versioning. Include a write
    // so the comparison runs in the trial over this virtual head.
    let mut checks = operations(&[
        r#"{"op":"set","path":"/content","property":"title","value":{"type":"String","value":"Changed"}}"#,
        r#"{"op":"test","path":"/content","property":"data","equals":{"type":"Binary","value":{"file":"content.bin"}}}"#,
    ]);
    checks[1].resolve_binary_files(&scratch.0);
    let checked = stage(
        &staged,
        first.head_after.unwrap(),
        &checks,
        NewBinaries::DataStore(&data),
        &SessionValues::default(),
        true,
        &mut || Ok(RecordWriter::new(staged.sink(), GENERATION)),
    )
    .unwrap();
    assert!(checked.head_after.is_some());
    assert_eq!(checked.created_binaries.len(), 0);
    assert_eq!(files_below(&directory).len(), 0);
}

#[test]
fn a_trial_record_is_private_to_its_own_shadow() {
    use super::{ExternalBlobProblem, external_content};

    let scratch = Scratch::new("private-trial-record");
    let data = DataStore::open(&DataStoreOptions::new(&scratch.0), &[]).unwrap();
    let trial = data.hashing();
    let bytes = content(20_000);
    let identifier = trial.identifier(&bytes, &mut std::io::empty()).unwrap();
    assert_eq!(external_content(Some(&trial), &identifier).unwrap(), bytes);
    assert!(matches!(
        external_content(Some(&data), &identifier),
        Err(ExternalBlobProblem::NotFound(_))
    ));
    assert_eq!(files_below(&scratch.0).len(), 0);
}

#[path = "data_store_retry_tests.rs"]
mod retry;
