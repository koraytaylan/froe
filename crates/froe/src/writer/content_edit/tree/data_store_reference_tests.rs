//! Archive references outlive the content that created them. A directory
//! match may be in an older archive, past any number of missing records.

use std::path::Path;

use super::{DataStore, DataStoreOptions, record_path};
use crate::writer::content_edit::fixture::{Node, disk_store, operations, standard_types};
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::content_edit::{EditOptions, plan_edit};
use crate::writer::store_writer::WritableRepository;

/// SHA-256 of `abc`.
const LIVE: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn place_record(root: &Path) {
    let path = record_path(root, LIVE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"abc").unwrap();
}

fn store_with_stale_references(directory: &Path) {
    let content = Node::typed("nt:unstructured").external("data", &[&format!("{LIVE}#3")], false);
    disk_store(directory, &standard_types(), vec![("content", content)]);

    // A newer archive contains 64 distinct ids, none reachable from the
    // head. These are exactly the records the old sample would probe.
    let store = WritableRepository::open(directory).unwrap();
    let mut writer = store.record_writer(store.writing_generation().unwrap());
    for number in 0..64 {
        writer
            .write_external_binary_identifier(&format!("{number:064x}#3"))
            .unwrap();
    }
    writer.finish().unwrap();
    store.close().unwrap();
}

#[test]
fn planning_finds_the_live_record_in_an_older_archive_after_64_missing_ids() {
    let scratch = Scratch::new("older-live-reference");
    let directory = scratch.0.join("store");
    let records = scratch.0.join("records");
    store_with_stale_references(&directory);
    place_record(&records);
    let options = EditOptions {
        data_store: Some(DataStoreOptions::new(records)),
        ..EditOptions::default()
    };
    let batch = operations(&[
        r#"{"op":"set","path":"/content","property":"title","value":{"type":"String","value":"Updated"}}"#,
    ]);
    let plan = plan_edit(&directory, &batch, &options).unwrap();
    assert!(plan.external_blob_store);
}

#[test]
fn planning_refuses_a_foreign_directory_even_after_64_missing_ids() {
    let scratch = Scratch::new("no-live-reference");
    let directory = scratch.0.join("store");
    let records = scratch.0.join("records");
    store_with_stale_references(&directory);
    std::fs::create_dir(&records).unwrap();
    let options = EditOptions {
        data_store: Some(DataStoreOptions::new(records)),
        ..EditOptions::default()
    };
    let error = plan_edit(&directory, &[], &options).unwrap_err();
    assert!(matches!(
        error,
        EditError::Refused {
            problem: EditProblem::Refused {
                rule: "R-external-blob-store",
                ref details,
                ..
            },
            ..
        } if details.contains("holds none of the records")
    ));
}

#[test]
fn the_first_match_for_each_condition_finishes_the_scan() {
    let scratch = Scratch::new("mixed-reference-forms");
    place_record(&scratch.0);
    let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[]).unwrap();
    let identifiers = [LIVE, "0x00#1"]
        .into_iter()
        .chain(std::iter::once_with(|| panic!("read past both matches")));
    assert!(store.check_existing(identifiers, "here").unwrap());
}

#[cfg(unix)]
#[test]
fn a_record_below_a_linked_bucket_does_not_identify_the_directory() {
    let scratch = Scratch::new("linked-record-bucket");
    let directory = scratch.0.join("store");
    let records = scratch.0.join("records");
    store_with_stale_references(&directory);
    place_record(&scratch.0);
    std::fs::create_dir(&records).unwrap();
    std::os::unix::fs::symlink(scratch.0.join("ba"), records.join("ba")).unwrap();
    let options = EditOptions {
        data_store: Some(DataStoreOptions::new(records)),
        ..EditOptions::default()
    };
    let error = plan_edit(&directory, &[], &options).unwrap_err();
    assert!(error.to_string().contains("holds none of the records"));
}
