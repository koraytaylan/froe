//! A corrupt existing record cannot authorize publication of a new blob id.

use std::ffi::OsStr;
use std::fs::File;
use std::time::{Duration, SystemTime};

use crate::error::Error;
use crate::sha256::{Sha256, lower_hex};
use crate::writer::content_edit::fixture::{Node, disk_store, standard_types};
use crate::writer::content_edit::operation_tests::{Scratch, files, set_binary_file};
use crate::writer::content_edit::{EditError, EditOptions, apply_edit};

use super::super::{DataStore, DataStoreOptions, record_path};

fn digest(bytes: &[u8]) -> String {
    let mut sha = Sha256::new();
    sha.update(bytes);
    lower_hex(&sha.finish())
}

#[test]
fn same_length_corrupt_record_refuses_apply_before_publication() {
    let scratch = Scratch::new("data-store-corrupt-existing");
    let store = scratch.0.join("segmentstore");
    let tracker = scratch.0.join("blobids");
    let data = scratch.0.join("datastore");
    std::fs::create_dir_all(&tracker).unwrap();
    std::fs::create_dir_all(&data).unwrap();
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

    // Only the last byte differs, well beyond the first streaming chunk.
    let bytes = vec![7; 300_000];
    let name = digest(&bytes);
    let path = record_path(&data, &name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let input = scratch.0.join("input.bin");
    std::fs::write(&input, &bytes).unwrap();
    let mut corrupt = bytes;
    *corrupt.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &corrupt).unwrap();
    File::open(&path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();

    let mut before = files(&store);
    before.remove(OsStr::new("repo.lock"));
    let error = apply_edit(
        &store,
        vec![set_binary_file("/content/page", "binary", &input)],
        EditOptions {
            data_store: Some(DataStoreOptions::new(&data)),
            ..EditOptions::default()
        },
    )
    .expect_err("same-length corrupt record was accepted");
    assert!(
        matches!(
            error,
            EditError::Store(Error::InvalidFormat { ref details })
                if details.contains("SHA-256 collision") && details.contains(&name)
        ),
        "{error}"
    );
    let mut after = files(&store);
    after.remove(OsStr::new("repo.lock"));
    assert_eq!(before, after, "no changes to the journal or archives");
    assert!(files(&tracker).is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), corrupt);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(
        std::fs::read_dir(&data).unwrap().count(),
        1,
        "no temporary file left"
    );
}

#[test]
fn corrupt_record_is_refused_even_when_timestamp_needs_no_refresh() {
    let scratch = Scratch::new("data-store-corrupt-future");
    let data = DataStore::open(&DataStoreOptions::new(&scratch.0), &[])
        .unwrap()
        .writing();
    let bytes = vec![7; 300_000];
    let name = digest(&bytes);
    let path = record_path(&scratch.0, &name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let corrupt = vec![8; bytes.len()];
    std::fs::write(&path, &corrupt).unwrap();
    File::open(&path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(3_600))
        .unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();

    let error = data.identifier(&bytes, &mut std::io::empty()).unwrap_err();
    assert!(
        matches!(error, Error::InvalidFormat { ref details } if details.contains("SHA-256 collision")),
        "{error}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), corrupt);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        modified
    );
}
