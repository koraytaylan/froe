use super::{FLUSH_RECERTIFY_HOOK, FlushRecertifyHookPoint};
use crate::segment::record::RecordIdentifier;
use crate::store::Repository;
use crate::writer::record_writer::ChildNodesToWrite;
use crate::writer::repository_lock::RepositoryLock;
use crate::writer::store_writer::repository::WritableRepository;
use crate::writer::store_writer::test_support::{TestDirectory, open_prepared_store};
use std::sync::Arc;

struct ArmedFlushHook;

impl ArmedFlushHook {
    fn arm(point: FlushRecertifyHookPoint, callback: impl FnMut() + 'static) -> Self {
        FLUSH_RECERTIFY_HOOK.with(|slot| {
            *slot.borrow_mut() = Some((point, Box::new(callback)));
        });
        Self
    }
}

impl Drop for ArmedFlushHook {
    fn drop(&mut self) {
        FLUSH_RECERTIFY_HOOK.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }
}

fn write_empty_child_head(store: &WritableRepository, name: &str) -> RecordIdentifier {
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let child = writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
        .expect("child");
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: name.to_owned(),
                node: child,
            },
            &[],
        )
        .expect("root");
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("super root");
    writer.finish().expect("finish");
    head
}

#[test]
fn flush_respects_journal_size_limit_including_a_missing_separator() {
    use crate::journal::MAX_JOURNAL_BYTES;
    use std::io::{Seek, SeekFrom, Write};

    for terminated in [true, false] {
        let directory = TestDirectory::new("flush-size-limit");
        let store = WritableRepository::open(&directory.path).expect("bootstrap");
        store.flush().expect("persist original head");
        let old_head = store.head();
        let new_head = write_empty_child_head(&store, "new");
        assert!(store.compare_and_set_head(old_head, new_head));

        // Leave room for exactly the new line, using the bootstrap timestamp
        // to measure its width. A sparse, space-free tail keeps parsing cheap.
        let path = directory.path.join("journal.log");
        let original = std::fs::read_to_string(&path).expect("read journal");
        let (_, timestamp_with_lf) = original.rsplit_once(' ').expect("timestamp");
        let line = format!(
            "{}:{} root {timestamp_with_lf}",
            new_head.segment, new_head.record_number as i32
        );
        let before = MAX_JOURNAL_BYTES - line.len() as u64;
        let mut journal = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open journal");
        journal.seek(SeekFrom::Start(before - 1)).expect("seek");
        journal
            .write_all(if terminated { b"\n" } else { b"x" })
            .expect("pad");
        drop(journal);

        let (expected_head, expected_len) = if terminated {
            store.flush().expect("exactly at the limit");
            (new_head, MAX_JOURNAL_BYTES)
        } else {
            let error = store
                .flush()
                .expect_err("separator would put us one byte over");
            assert!(matches!(error, crate::error::Error::InvalidFormat { .. }));
            (old_head, before)
        };
        assert_eq!(store.head(), expected_head);
        assert_eq!(store.lock_write_state().persisted_head, Some(expected_head));
        store.close().expect("close without another append");
        assert_eq!(
            std::fs::metadata(&path).expect("journal size").len(),
            expected_len
        );
        let reopened = Repository::open_regular(&directory.path).expect("reopen");
        assert_eq!(reopened.head().record_identifier(), expected_head);
    }
}

#[test]
fn flush_rolls_back_journal_when_post_write_recertify_fails_on_substituted_archive() {
    let directory = TestDirectory::new("flush-recertify-rollback");
    {
        let store = WritableRepository::open(&directory.path).expect("bootstrap");
        store.close().expect("close");
    }
    let journal_path = directory.path.join("journal.log");
    let journal_before = std::fs::read(&journal_path).expect("read initial journal");

    let lock = Arc::new(RepositoryLock::acquire(&directory.path).expect("acquire lock"));
    let store = open_prepared_store(&directory.path, Arc::clone(&lock));
    let old_head = store.head();
    let new_head = write_empty_child_head(&store, "post-write-substitute");
    assert!(store.compare_and_set_head(old_head, new_head));

    let archive_path = directory.path.join("data00001a.tar");
    let displaced_path = directory.path.join("data00001a.tar.substituted");
    let _hook = ArmedFlushHook::arm(FlushRecertifyHookPoint::AfterJournalSync, move || {
        std::fs::rename(&archive_path, &displaced_path).expect("displace certified archive");
        std::fs::write(&archive_path, b"substituted archive\n").expect("write substituted archive");
    });

    let error = store
        .flush()
        .expect_err("flush must fail when post-write recertify sees a substituted archive");
    assert!(
        matches!(error, crate::error::Error::InvalidFormat { .. }),
        "expected InvalidFormat from recertify, got {error:?}"
    );

    let journal_after_flush =
        std::fs::read_to_string(&journal_path).expect("read journal after flush rollback");
    assert_eq!(
        journal_after_flush.as_bytes(),
        journal_before.as_slice(),
        "journal must roll back byte-for-byte on post-write recertify failure"
    );
    assert!(
        !journal_after_flush.contains(&new_head.segment.to_string()),
        "rolled-back journal must not contain new_head"
    );

    let close_error = store
        .close()
        .expect_err("close must fail after substituted archive rollback");
    assert!(
        matches!(close_error, crate::error::Error::InvalidFormat { .. }),
        "expected InvalidFormat from close, got {close_error:?}"
    );

    let journal_after_close =
        std::fs::read_to_string(&journal_path).expect("read journal after close");
    assert_eq!(
        journal_after_close.as_bytes(),
        journal_before.as_slice(),
        "journal must still exclude new_head after close"
    );
    assert!(
        !journal_after_close.contains(&new_head.segment.to_string()),
        "journal must not contain new_head after close"
    );

    std::fs::remove_file(directory.path.join("data00001a.tar")).expect("remove placeholder");
    let reopened = Repository::open_regular(&directory.path).expect("reopen at old head");
    assert_eq!(reopened.head().record_identifier(), old_head);
}

#[test]
fn flush_does_not_write_separator_when_pre_write_recertify_fails_on_substituted_archive() {
    let directory = TestDirectory::new("flush-prewrite-recertify");
    {
        let store = WritableRepository::open(&directory.path).expect("bootstrap");
        store.close().expect("close");
    }
    let journal_path = directory.path.join("journal.log");
    let mut journal_without_newline = std::fs::read(&journal_path).expect("read journal");
    assert_eq!(journal_without_newline.pop(), Some(b'\n'));
    std::fs::write(&journal_path, &journal_without_newline)
        .expect("rewrite journal without trailing newline");

    let lock = Arc::new(RepositoryLock::acquire(&directory.path).expect("acquire lock"));
    let store = open_prepared_store(&directory.path, Arc::clone(&lock));
    let old_head = store.head();
    let new_head = write_empty_child_head(&store, "pre-write-substitute");
    assert!(store.compare_and_set_head(old_head, new_head));

    let archive_path = directory.path.join("data00001a.tar");
    let displaced_path = directory.path.join("data00001a.tar.substituted");
    let _hook = ArmedFlushHook::arm(FlushRecertifyHookPoint::BeforeJournalWrite, move || {
        std::fs::rename(&archive_path, &displaced_path).expect("displace certified archive");
        std::fs::write(&archive_path, b"substituted archive\n").expect("write substituted archive");
    });

    let error = store
        .flush()
        .expect_err("flush must fail when pre-write recertify sees a substituted archive");
    assert!(
        matches!(error, crate::error::Error::InvalidFormat { .. }),
        "expected InvalidFormat from recertify, got {error:?}"
    );
    assert_eq!(
        std::fs::read(&journal_path).expect("read journal after failed pre-write recertify"),
        journal_without_newline,
        "separator byte must not be written before pre-write recertify passes"
    );
    let _ = store.close();
    assert_eq!(
        std::fs::read(&journal_path).expect("read journal after close"),
        journal_without_newline,
        "journal must remain untouched after close"
    );
}

#[test]
fn conditional_publication_rejects_invalid_heads_without_shadowing_the_durable_head() {
    let directory = TestDirectory::new("conditional-invalid-head");
    let store = WritableRepository::open(&directory.path).unwrap();
    store.flush().unwrap();
    let durable = store.head();
    let journal = directory.path.join("journal.log");
    let before = std::fs::read(&journal).unwrap();
    let missing = RecordIdentifier::new(durable.segment, 999_999);
    let segment_info = RecordIdentifier::new(durable.segment, 0);
    let ordinary_node = store
        .head_node()
        .child_node("root")
        .unwrap()
        .unwrap()
        .record_identifier();
    let mut writer = store.record_writer(store.writing_generation().unwrap());
    let dangling_root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: missing,
            },
            &[],
        )
        .unwrap();
    writer.finish().unwrap();

    // A stale expectation takes precedence even for a bad candidate.
    assert!(
        !store
            .compare_and_flush_head(ordinary_node, missing)
            .unwrap()
    );
    for candidate in [missing, segment_info, ordinary_node, dangling_root] {
        store
            .compare_and_flush_head(durable, candidate)
            .unwrap_err();
        assert_eq!(store.head(), durable);
        assert_eq!(store.lock_write_state().persisted_head, Some(durable));
        assert_eq!(std::fs::read(&journal).unwrap(), before);
    }
    store.close().unwrap();
    assert_eq!(std::fs::read(&journal).unwrap(), before);
    let reopened = Repository::open_regular(&directory.path).unwrap();
    assert_eq!(reopened.head_record_identifier(), durable);
    reopened.content_root().unwrap().template().unwrap();
}

#[test]
fn conditional_publication_reads_a_valid_head_from_the_open_archive_on_cache_miss() {
    let directory = TestDirectory::new("conditional-cold-head");
    let store = WritableRepository::open(&directory.path).unwrap();
    store.flush().unwrap();
    let previous = store.head();
    let candidate = write_empty_child_head(&store, "published");
    store.session_segment_cache.write().unwrap().clear();
    assert!(store.compare_and_flush_head(previous, candidate).unwrap());
    assert_eq!(store.head(), candidate);
    store.close().unwrap();
    let reopened = Repository::open_regular(&directory.path).unwrap();
    assert_eq!(reopened.head_record_identifier(), candidate);
    assert!(reopened.node_at_path("/published").unwrap().is_some());
}

#[test]
fn conditional_publication_does_not_roll_back_someone_elses_pending_head() {
    let directory = TestDirectory::new("conditional-flush");
    let store = WritableRepository::open(&directory.path).unwrap();
    store.flush().unwrap();
    let durable = store.head();
    let first = write_empty_child_head(&store, "first");
    let second = write_empty_child_head(&store, "second");
    assert!(store.compare_and_set_head(durable, first));
    assert!(!store.compare_and_flush_head(durable, second).unwrap());
    let journal = std::fs::OpenOptions::new()
        .write(true)
        .open(directory.path.join("journal.log"))
        .unwrap();
    let original_len = journal.metadata().unwrap().len();
    journal.set_len(crate::journal::MAX_JOURNAL_BYTES).unwrap();
    assert!(store.compare_and_flush_head(first, second).is_err());
    assert_eq!(store.head(), first);
    assert!(
        store.flush().is_err(),
        "the pending revision still needs space"
    );
    assert_eq!(store.head(), durable);
    journal.set_len(original_len).unwrap();
    assert!(store.compare_and_flush_head(durable, first).unwrap());
    assert!(!store.compare_and_flush_head(durable, second).unwrap());
    store.close().unwrap();
    assert_eq!(
        Repository::open_regular(&directory.path)
            .unwrap()
            .head_record_identifier(),
        first
    );
}
