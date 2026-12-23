//! Writable base archive lookup and cache regression tests.

use super::WritableRepository;
use crate::cache::BoundedCache;
use crate::content::provider::SegmentProvider;
use crate::error::Error;
use crate::writer::store_writer::test_support::{
    TestArchiveEntry, TestDirectory, bulk_identifier, generation, write_test_archive,
};
use std::cell::Cell;
use std::sync::Arc;

thread_local! {
    pub(super) static BASE_SEGMENT_ARCHIVE_SEARCHES: Cell<usize> = const { Cell::new(0) };
}

fn open_store_with_duplicate_base_segment(directory: &TestDirectory) -> WritableRepository {
    WritableRepository::open(&directory.path)
        .expect("bootstrap writer")
        .close()
        .expect("close bootstrap archive");

    let duplicate = bulk_identifier(1);
    let generation = generation(0, 0, false);
    let older = TestArchiveEntry::new(duplicate, 64, generation);
    let newer = TestArchiveEntry {
        content: vec![2; 64],
        ..older.clone()
    };
    let unrelated = TestArchiveEntry::new(bulk_identifier(2), 64, generation);
    write_test_archive(directory, "data00001a.tar", &[older]);
    write_test_archive(directory, "data00002a.tar", &[newer]);
    write_test_archive(directory, "data00003a.tar", &[unrelated]);

    WritableRepository::open(&directory.path).expect("open store with duplicate base segment")
}

#[test]
fn a_warm_base_segment_read_skips_the_archive_search() {
    let directory = TestDirectory::new("base-segment-location-hit");
    let store = open_store_with_duplicate_base_segment(&directory);
    let identifier = bulk_identifier(1);
    let searches = BASE_SEGMENT_ARCHIVE_SEARCHES.get();

    let first = store.segment(identifier).expect("read duplicate segment");
    assert_eq!(&*first.bytes, &[2; 64], "the newest copy takes precedence");
    assert_eq!(BASE_SEGMENT_ARCHIVE_SEARCHES.get(), searches + 1);

    let second = store.segment(identifier).expect("read cached segment");
    assert_eq!(&*second.bytes, &*first.bytes);
    assert!(Arc::ptr_eq(&first.structure, &second.structure));
    assert_eq!(BASE_SEGMENT_ARCHIVE_SEARCHES.get(), searches + 1);
}

#[test]
fn an_evicted_base_segment_location_is_found_again() {
    let directory = TestDirectory::new("base-segment-location-eviction");
    let mut store = open_store_with_duplicate_base_segment(&directory);
    let identifier = bulk_identifier(1);
    store.segment(identifier).expect("size one cached segment");
    let cache = store
        .parsed_segment_cache
        .get_mut()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *cache = BoundedCache::new(cache.used_bytes());

    let first = store.segment(identifier).expect("populate cache");
    store
        .segment(bulk_identifier(2))
        .expect("another segment evicts the first");
    let searches = BASE_SEGMENT_ARCHIVE_SEARCHES.get();
    let reread = store.segment(identifier).expect("find evicted segment");
    assert_eq!(&*reread.bytes, &*first.bytes);
    assert_eq!(BASE_SEGMENT_ARCHIVE_SEARCHES.get(), searches + 1);
}

#[test]
fn retiring_base_archives_clears_cached_locations() {
    let directory = TestDirectory::new("base-segment-location-retirement");
    let mut store = open_store_with_duplicate_base_segment(&directory);
    let identifier = bulk_identifier(1);
    store.segment(identifier).expect("populate cache");

    store.retire_base_archives(1).expect("retire base archives");

    assert!(
        store
            .parsed_segment_cache
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
    assert!(matches!(
        store.segment(identifier),
        Err(Error::SegmentNotFound { segment_identifier }) if segment_identifier == identifier
    ));
}

/// An archive that rotation could not finish has no index. Starting the next
/// archive beside it would make it look damaged rather than merely unfinished.
#[test]
fn a_failed_rotation_ends_the_session_before_another_archive_starts() {
    let directory = TestDirectory::new("failed-rotation");
    let mut store = WritableRepository::open(&directory.path).expect("open");
    let write = |store: &WritableRepository, text: &str| {
        let mut writer = store.record_writer(store.writing_generation().expect("generation"));
        writer.write_string(text).expect("value");
        writer.finish().map(|_| ())
    };
    write(&store, "in the open archive").expect("first");
    let durable = store.head();
    let head = {
        let mut writer = store.record_writer(store.writing_generation().expect("generation"));
        let children = crate::writer::record_writer::ChildNodesToWrite::Zero;
        let head = writer.write_node(None, &[], &children, &[]).expect("head");
        writer.finish().expect("finish");
        head
    };
    let journal = std::fs::read(directory.path.join("journal.log")).expect("journal");
    store.maximum_archive_size = 1;
    // The finished archive is reopened by its path, which is gone.
    std::fs::remove_file(directory.path.join("data00000a.tar")).expect("unlink");
    write(&store, "the write that rotates").expect_err("the archive cannot be reopened");
    let refusal = write(&store, "a queued write").expect_err("the session is over");
    assert!(
        refusal.to_string().contains("accepts no further segments"),
        "{refusal}"
    );
    assert!(!directory.path.join("data00001a.tar").exists());

    // The head was complete before the failure, but its archive is not.
    assert!(store.compare_and_set_head(durable, head));
    let refusal = store.flush().expect_err("the head is not durable");
    assert!(
        refusal.to_string().contains("publishes no further head"),
        "{refusal}"
    );
    store.close().expect_err("nor does closing publish it");
    let after = std::fs::read(directory.path.join("journal.log")).expect("journal");
    assert_eq!(after, journal);
}
