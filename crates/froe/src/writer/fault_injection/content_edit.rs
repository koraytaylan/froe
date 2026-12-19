//! The content edit's durability boundaries (plan 0011's mutation table).
//!
//! Everything an edit writes before the head moves is additive — fresh
//! archives holding records nothing reachable from the head refers to — so
//! a fault anywhere before the flush must leave the store it started from,
//! plus at most that orphan output, which a later compaction retires.
//! `compare_and_set_head` writes nothing, so the boundaries on either side
//! of it observe one on-disk prefix.
//!
//! With a data store named, the batch's new records are written and
//! fsynced before any of that (`content-edit.after-data-store-write`):
//! content-addressed, they may outlive a failed batch unreferenced, and a
//! retry finds them in place.

use std::path::Path;

use crate::writer::content_edit::fixture::operations;
use crate::writer::content_edit::{DataStoreOptions, EditOptions, apply_edit};
use crate::writer::fault_injection::{CRASH_MODE, ERROR_MODE, VERIFIED_EXIT_CODE};

pub(crate) const CONTENT_EDIT_SCENARIO: &str = "content-edit";

const SET_TITLE: &str = r#"{"op":"set","path":"/content/page","property":"jcr:title","value":{"type":"String","value":"Welcome"}}"#;

/// The cutpoint between the data-store writes and the segments.
pub(crate) const AFTER_DATA_STORE_WRITE: &str = "content-edit.after-data-store-write";

/// The data store next to `store`, and the batch line writing the binary
/// file next to it into a property of `/content/page`.
pub(crate) fn data_store_batch(store: &Path) -> (DataStoreOptions, String) {
    let parent = store.parent().expect("the store has a parent directory");
    let line = format!(
        r#"{{"op":"set","path":"/content/page","property":"data","value":{{"type":"Binary","value":{{"file":"{}"}}}}}}"#,
        parent.join("data.bin").display()
    );
    (DataStoreOptions::new(parent.join("datastore")), line)
}

/// The child: apply the fixture batch with the cutpoint armed — for the
/// data-store cutpoint, a batch with a binary for the data store.
pub(crate) fn run_content_edit_child(store: &Path, cutpoint: &str, mode: &str) {
    let outcome = if cutpoint == AFTER_DATA_STORE_WRITE {
        let (data_store, line) = data_store_batch(store);
        let options = EditOptions {
            data_store: Some(data_store),
            ..EditOptions::default()
        };
        apply_edit(store, operations(&[&line]), options)
    } else {
        apply_edit(store, operations(&[SET_TITLE]), EditOptions::default())
    };
    match mode {
        ERROR_MODE => {
            let error = outcome.expect_err("the edit completed without the injected error");
            let crate::writer::content_edit::EditError::Store(error) = error else {
                panic!("expected a store error, got {error}");
            };
            super::assert_publication_error(store, cutpoint, &error);
            assert!(
                error.to_string().contains(cutpoint),
                "the edit failed before {cutpoint}: {error}"
            );
        }
        CRASH_MODE => match outcome {
            Ok(_) => panic!("the edit completed without reaching {cutpoint}"),
            Err(error) => panic!("the edit failed before {cutpoint}: {error}"),
        },
        other => panic!("unsupported content-edit fault mode {other}"),
    }
    // SAFETY: `_exit` has no memory-safety preconditions and this is an
    // isolated child whose error path was checked above.
    unsafe { libc::_exit(VERIFIED_EXIT_CODE) }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::path::Path;

    use super::{AFTER_DATA_STORE_WRITE, CONTENT_EDIT_SCENARIO, data_store_batch};
    use crate::store::Repository;
    use crate::writer::compaction::CompactionKind;
    use crate::writer::content_edit::operation_tests::{Scratch, files, write_edit_fixture};
    use crate::writer::fault_injection::test_support::{run_crash_child, run_error_child};
    use crate::writer::maintenance::{CompactionOptions, MaintenanceTask, compact};
    use crate::writer::repository_lock::RepositoryLock;

    const AFTER_LOCK: &str = "content-edit.after-lock";
    const BEFORE_HEAD_PUBLISH: &str = "content-edit.before-head-publish";
    const AFTER_HEAD_PUBLISH_BEFORE_FLUSH: &str = "content-edit.after-head-publish-before-flush";
    const BEFORE_APPLIED_VERIFICATION: &str = "content-edit.before-applied-verification";

    fn store() -> (Scratch, std::path::PathBuf) {
        let scratch = Scratch::new("fault");
        let store = scratch.0.join("store");
        write_edit_fixture(&store);
        (scratch, store)
    }

    fn title(store: &Path) -> String {
        let repository = Repository::open(store).unwrap();
        let page = repository.node_at_path("/content/page").unwrap().unwrap();
        format!("{:?}", page.property("jcr:title").unwrap().unwrap().values)
    }

    /// The original store, byte for byte, plus at most new files.
    fn assert_the_original_store_survived(
        store: &Path,
        before: &BTreeMap<OsString, Vec<u8>>,
        head: crate::segment::record::RecordIdentifier,
    ) {
        let after = files(store);
        for (name, bytes) in before {
            if name == "repo.lock" {
                continue;
            }
            assert_eq!(
                after.get(name),
                Some(bytes),
                "{} changed",
                Path::new(name).display()
            );
        }
        assert_eq!(
            Repository::open(store).unwrap().head_record_identifier(),
            head
        );
        assert!(title(store).contains("Home"));
        drop(RepositoryLock::acquire(store).expect("the lock is released"));
    }

    fn assert_a_later_compaction_reclaims_the_orphans(
        store: &Path,
        before: &BTreeMap<OsString, Vec<u8>>,
    ) {
        let orphans: Vec<OsString> = files(store)
            .into_keys()
            .filter(|name| {
                !before.contains_key(name)
                    && Path::new(name)
                        .extension()
                        .is_some_and(|extension| extension == "tar")
            })
            .collect();
        assert!(!orphans.is_empty(), "the failed edit appended no archive");
        compact(
            store,
            CompactionOptions::default()
                .with_tasks([MaintenanceTask::Segments])
                .with_compaction(CompactionKind::Full),
        )
        .expect("a later compaction runs over the orphan output");
        let after = files(store);
        for orphan in &orphans {
            assert!(
                !after.contains_key(orphan),
                "{} survived compaction",
                Path::new(orphan).display()
            );
        }
    }

    fn head(store: &Path) -> crate::segment::record::RecordIdentifier {
        Repository::open(store).unwrap().head_record_identifier()
    }

    #[test]
    fn an_edit_killed_while_holding_the_lock_leaves_the_store_unchanged() {
        let (_scratch, store) = store();
        let before = files(&store);
        let head_before = head(&store);
        run_crash_child(&store, CONTENT_EDIT_SCENARIO, AFTER_LOCK);
        assert_the_original_store_survived(&store, &before, head_before);
        assert_eq!(
            files(&store).len(),
            before.len() + usize::from(!before.contains_key(&OsString::from("repo.lock")))
        );
    }

    #[test]
    fn an_injected_error_before_head_publish_leaves_the_head_unmoved() {
        let (_scratch, store) = store();
        let before = files(&store);
        let head_before = head(&store);
        run_error_child(&store, CONTENT_EDIT_SCENARIO, BEFORE_HEAD_PUBLISH);
        assert_the_original_store_survived(&store, &before, head_before);
        assert_a_later_compaction_reclaims_the_orphans(&store, &before);
    }

    #[test]
    fn an_edit_killed_before_publication_leaves_only_an_unreferenced_archive() {
        let (_scratch, store) = store();
        let before = files(&store);
        let head_before = head(&store);
        run_crash_child(&store, CONTENT_EDIT_SCENARIO, BEFORE_HEAD_PUBLISH);
        assert_the_original_store_survived(&store, &before, head_before);
    }

    #[test]
    fn a_flush_failure_reports_which_heads_are_possible() {
        let (_scratch, store) = store();
        let before = files(&store);
        let head_before = head(&store);
        run_error_child(
            &store,
            CONTENT_EDIT_SCENARIO,
            AFTER_HEAD_PUBLISH_BEFORE_FLUSH,
        );
        // The returned error restored the session's head before closing,
        // so the one possible head is the old one.
        assert_the_original_store_survived(&store, &before, head_before);
        assert_a_later_compaction_reclaims_the_orphans(&store, &before);
    }

    #[test]
    fn an_edit_killed_during_flush_reopens_at_the_old_or_new_head() {
        let (_scratch, store) = store();
        let before = files(&store);
        let head_before = head(&store);
        run_crash_child(
            &store,
            CONTENT_EDIT_SCENARIO,
            AFTER_HEAD_PUBLISH_BEFORE_FLUSH,
        );
        // Death before the journal line: the old head, byte-identical.
        assert_the_original_store_survived(&store, &before, head_before);
    }

    /// The data store's records: relative path to content.
    fn records(directory: &Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
        fn walk(root: &Path, directory: &Path, found: &mut BTreeMap<std::path::PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, found);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    found.insert(path.strip_prefix(root).unwrap().to_owned(), bytes);
                }
            }
        }
        let mut found = BTreeMap::new();
        walk(directory, directory, &mut found);
        found
    }

    /// A store, a 40 000-byte binary file and an empty data store next to
    /// it; the content and the record's relative path.
    fn data_store_fixture() -> (Scratch, std::path::PathBuf, Vec<u8>, std::path::PathBuf) {
        let (scratch, store) = store();
        let content: Vec<u8> = (0..40_000u32).map(|index| (index % 239) as u8).collect();
        std::fs::write(scratch.0.join("data.bin"), &content).unwrap();
        std::fs::create_dir(scratch.0.join("datastore")).unwrap();
        let mut sha = crate::sha256::Sha256::new();
        sha.update(&content);
        let name = crate::sha256::lower_hex(&sha.finish());
        let record = Path::new(&name[0..2])
            .join(&name[2..4])
            .join(&name[4..6])
            .join(&name);
        (scratch, store, content, record)
    }

    /// After the fault: the head unmoved, the record in place and only it,
    /// and a retry publishing the id of the very same record.
    fn assert_a_retry_reuses_the_record(
        scratch: &Scratch,
        store: &Path,
        content: &[u8],
        record: &Path,
    ) {
        let data_store = scratch.0.join("datastore");
        let left = records(&data_store);
        assert_eq!(
            left.keys().collect::<Vec<_>>(),
            [record],
            "the fault left exactly the record, and no temporary file"
        );
        assert_eq!(left[record], content);
        let (options, line) = data_store_batch(store);
        let outcome = crate::writer::content_edit::apply_edit(
            store,
            crate::writer::content_edit::fixture::operations(&[&line]),
            crate::writer::content_edit::EditOptions {
                data_store: Some(options),
                ..crate::writer::content_edit::EditOptions::default()
            },
        )
        .expect("a retry succeeds over the leftover record");
        assert!(outcome.moved_the_head());
        assert_eq!(records(&data_store), left, "the retry rewrote nothing");
        let repository = Repository::open(store).unwrap();
        let page = repository.node_at_path("/content/page").unwrap().unwrap();
        let data = format!("{:?}", page.property("data").unwrap().unwrap().values);
        let identifier = format!(
            "{}#{}",
            record.file_name().unwrap().to_str().unwrap(),
            content.len()
        );
        assert!(data.contains(&identifier), "{data} names {identifier}");
    }

    #[test]
    fn an_injected_error_after_the_data_store_write_leaves_the_head_unmoved() {
        let (scratch, store, content, record) = data_store_fixture();
        let before = files(&store);
        let head_before = head(&store);
        run_error_child(&store, CONTENT_EDIT_SCENARIO, AFTER_DATA_STORE_WRITE);
        assert_the_original_store_survived(&store, &before, head_before);
        assert_a_retry_reuses_the_record(&scratch, &store, &content, &record);
    }

    #[test]
    fn an_edit_killed_after_the_data_store_write_leaves_the_head_unmoved() {
        let (scratch, store, content, record) = data_store_fixture();
        let before = files(&store);
        let head_before = head(&store);
        run_crash_child(&store, CONTENT_EDIT_SCENARIO, AFTER_DATA_STORE_WRITE);
        assert_the_original_store_survived(&store, &before, head_before);
        assert_a_retry_reuses_the_record(&scratch, &store, &content, &record);
    }

    #[test]
    fn close_failure_reports_uncertain_publication_with_the_new_title_visible() {
        let (_scratch, store) = store();
        run_error_child(
            &store,
            CONTENT_EDIT_SCENARIO,
            crate::writer::fault_injection::CLOSE_BEFORE_DIRECTORY_SYNC,
        );
        assert!(title(&store).contains("Welcome"));
    }

    #[test]
    fn a_failed_applied_state_verification_reports_rather_than_repairs() {
        let (_scratch, store) = store();
        let head_before = head(&store);
        run_error_child(&store, CONTENT_EDIT_SCENARIO, BEFORE_APPLIED_VERIFICATION);
        assert_ne!(
            head(&store),
            head_before,
            "this boundary is after publication"
        );
        assert!(title(&store).contains("Welcome"));
        assert!(
            crate::tooling::check_consistency(
                &store,
                &["/".to_owned()],
                crate::tooling::BinaryCheck::EveryBlock,
                1
            )
            .expect("check the store")
            .has_good_revision()
        );
    }
}
