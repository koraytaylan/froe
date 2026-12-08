//! The content edit's durability boundaries (plan 0011's mutation table).
//!
//! Everything an edit writes before the head moves is additive — fresh
//! archives holding records nothing reachable from the head refers to — so
//! a fault anywhere before the flush must leave the store it started from,
//! plus at most that orphan output, which a later compaction retires.
//! `compare_and_set_head` writes nothing, so the boundaries on either side
//! of it observe one on-disk prefix.

use std::path::Path;

use crate::writer::content_edit::fixture::operations;
use crate::writer::content_edit::{EditOptions, apply_edit};
use crate::writer::fault_injection::{CRASH_MODE, ERROR_MODE, VERIFIED_EXIT_CODE};

pub(crate) const CONTENT_EDIT_SCENARIO: &str = "content-edit";

const SET_TITLE: &str = r#"{"op":"set","path":"/content/page","property":"jcr:title","value":{"type":"String","value":"Welcome"}}"#;

/// The child: apply the fixture batch with the cutpoint armed.
pub(crate) fn run_content_edit_child(store: &Path, cutpoint: &str, mode: &str) {
    let outcome = apply_edit(store, operations(&[SET_TITLE]), EditOptions::default());
    match mode {
        ERROR_MODE => {
            let error = outcome.expect_err("the edit completed without the injected error");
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

    use super::CONTENT_EDIT_SCENARIO;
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
