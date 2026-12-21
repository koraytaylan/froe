//! Where the head is and how it moves: the compare-and-set a caller
//! commits through, and the persisted value a rollback restores.

use super::{NodeState, Path, RecordIdentifier, Result, WritableRepository, open_journal_append};

/// Whether appending a journal entry first needs a line separator.
pub(in crate::writer::store_writer) fn journal_needs_separator(path: &Path) -> Result<bool> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = crate::index::lucene::check::open_regular_file_no_follow(path)?;
    let length = file.metadata()?.len();
    if length == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(!matches!(last[0], b'\n' | b'\r'))
}

impl WritableRepository {
    /// The current in-memory head record.
    #[must_use]
    pub fn head(&self) -> RecordIdentifier {
        self.lock_write_state().head
    }

    /// A fresh copy target has an in-memory bootstrap head but no journal entry.
    pub(in crate::writer) fn persisted_head(&self) -> Option<RecordIdentifier> {
        self.lock_write_state().persisted_head
    }

    /// Moves the in-memory head without flushing. A separate flush can
    /// publish a different caller's head. For a durable conditional commit
    /// use [`Self::compare_and_flush_head`].
    pub fn compare_and_set_head(
        &self,
        expected: RecordIdentifier,
        new_head: RecordIdentifier,
    ) -> bool {
        let mut state = self.lock_write_state();
        if state.head == expected {
            state.head = new_head;
            true
        } else {
            false
        }
    }

    /// Replaces the head unconditionally (the compaction primitive).
    pub fn replace_head(&self, new_head: RecordIdentifier) {
        self.lock_write_state().head = new_head;
    }

    /// Marks `head` as the persisted head after an out-of-band journal
    /// rewrite (compaction), so the next flush does not re-append a line —
    /// and reopens the journal handle onto the freshly written file, so a
    /// later head-moving flush in the same session appends to the live
    /// journal rather than the unlinked old inode.
    pub fn reset_persisted_head(&self, head: RecordIdentifier) -> Result<()> {
        let mut state = self.lock_write_state();
        state.head = head;
        state.persisted_head = Some(head);
        state.journal_file = open_journal_append(&self.directory.join("journal.log"), true)?;
        Ok(())
    }

    /// The head node state (the super-root).
    #[must_use]
    pub fn head_node(&self) -> NodeState<'_> {
        NodeState::new(self, self.head())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Repository;
    use crate::writer::record_writer::ChildNodesToWrite;
    use crate::writer::store_writer::test_support::*;
    use std::io::Write as _;

    #[test]
    fn prepared_count_includes_history_beyond_the_selected_head() {
        use crate::writer::RepositoryLock;
        use crate::writer::store_writer::next_cleanup_archive_number;
        use std::sync::Arc;

        let directory = TestDirectory::new("prepared-count");
        let store = WritableRepository::open(&directory.path).unwrap();
        let head = store.head();
        store.close().unwrap();
        let path = directory.path.join("journal.log");
        let line = std::fs::read_to_string(&path).unwrap();
        // Include a parseable entry with an invalid revision, an ignored
        // fragment, and enough older history to span several reader blocks.
        let history = format!("{}ignored\r\ninvalid root 1\n{line}", line.repeat(3000));
        std::fs::write(&path, history).unwrap();
        let lock = Arc::new(RepositoryLock::acquire(&directory.path).unwrap());
        let certified = next_cleanup_archive_number(&directory.path).unwrap();
        let (store, count) =
            WritableRepository::open_prepared_with_count(&directory.path, lock, certified).unwrap();
        assert_eq!(store.head(), head);
        assert_eq!(count, 3002);
        store.close().unwrap();
        let reopened = Repository::open(&directory.path).unwrap();
        assert_eq!(count, reopened.journal_entry_count());
    }

    #[test]
    fn flush_without_head_movement_syncs_segments_but_appends_no_journal_line() {
        let directory = TestDirectory::new("flush-pending");
        let store = WritableRepository::open(&directory.path).expect("bootstrap");
        // Write a segment without moving the head, then flush: the
        // archive fsync must run (flush succeeds with a pending writer)
        // while the journal stays untouched.
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("node");
        writer.finish().expect("finish");
        store.flush().expect("flush with pending segments");
        let journal = std::fs::read_to_string(directory.path.join("journal.log")).expect("journal");
        assert_eq!(
            journal.lines().count(),
            1,
            "only the bootstrap line: an unchanged head appends nothing"
        );
        store.close().expect("close");
    }

    #[test]
    fn flushing_without_head_movement_writes_no_journal_line() {
        let directory = TestDirectory::new("no-movement");
        let store = WritableRepository::open(&directory.path).expect("bootstrap");
        store.flush().expect("first flush");
        store.flush().expect("second flush");
        store.close().expect("close");
        let journal = std::fs::read_to_string(directory.path.join("journal.log")).expect("journal");
        assert_eq!(journal.lines().count(), 1);
    }

    #[test]
    fn head_moving_flush_separates_an_unterminated_malformed_journal_tail() {
        let directory = TestDirectory::new("torn-journal-tail");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close bootstrap");
        }
        let journal_path = directory.path.join("journal.log");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&journal_path)
            .expect("open journal for simulated torn append")
            .write_all(b"malformed-unterminated-tail")
            .expect("append torn tail");

        let committed_head = {
            let store = WritableRepository::open(&directory.path).expect("bind before torn tail");
            crate::writer::commit::create_checkpoint(&store, 10_000_000, &[])
                .expect("head-moving checkpoint");
            let head = store.head();
            store.close().expect("close after checkpoint");
            head
        };

        let journal = std::fs::read(&journal_path).expect("read journal");
        assert!(
            journal
                .windows(b"malformed-unterminated-tail\n".len())
                .any(|window| window == b"malformed-unterminated-tail\n"),
            "the new durable revision must not be concatenated to a malformed tail"
        );
        let committed_prefix = format!(
            "{}:{} root ",
            committed_head.segment, committed_head.record_number
        );
        assert!(
            journal
                .split(|byte| *byte == b'\n')
                .any(|line| line.starts_with(committed_prefix.as_bytes())),
            "the exact committed head must occupy its own journal line"
        );

        let repository = Repository::open(&directory.path).expect("reopen healthy repository");
        assert_eq!(repository.head_record_identifier(), committed_head);
        repository
            .content_root()
            .expect("content root remains readable");
        assert_eq!(repository.checkpoints().expect("checkpoints").len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn journal_needs_separator_and_reset_persisted_head_reject_symlinks() {
        let directory = TestDirectory::new("head-symlink-journal");
        let store = WritableRepository::open(&directory.path).expect("bootstrap");
        let head = store.head();

        let outside = directory.path.join("outside.log");
        std::fs::write(&outside, b"outside").expect("write outside");
        let symlink_path = directory.path.join("symlink-journal.log");
        std::os::unix::fs::symlink(&outside, &symlink_path).expect("symlink");
        journal_needs_separator(&symlink_path)
            .expect_err("journal_needs_separator must reject symlinks");

        let journal_path = directory.path.join("journal.log");
        std::fs::remove_file(&journal_path).expect("remove journal.log");
        std::os::unix::fs::symlink(&outside, &journal_path).expect("symlink journal.log");
        store
            .reset_persisted_head(head)
            .expect_err("reset_persisted_head must reject symlinked journal.log");
        assert_eq!(std::fs::read(&outside).expect("read outside"), b"outside");
    }
}
