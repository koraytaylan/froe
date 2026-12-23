//! Journal publication while holding the session write lock.
use super::*;
use crate::journal::MAX_JOURNAL_BYTES;

struct JournalAppend {
    bytes: String,
    original_len: u64,
}

impl JournalAppend {
    fn fits(&self) -> bool {
        self.original_len.saturating_add(self.bytes.len() as u64) <= MAX_JOURNAL_BYTES
    }

    fn require_space(&self) -> Result<()> {
        if self.fits() {
            Ok(())
        } else {
            Err(Error::InvalidFormat {
                details: format!(
                    "appending to journal.log would exceed maximum size of {MAX_JOURNAL_BYTES} bytes"
                ),
            })
        }
    }

    fn line(&self) -> &[u8] {
        self.bytes
            .strip_prefix('\n')
            .unwrap_or(&self.bytes)
            .as_bytes()
    }
}

impl WritableRepository {
    // A torn final line needs a separator, counted in the append but
    // omitted from the standalone line used for journal replacement.
    fn journal_append(&self, state: &WriteState, head: RecordIdentifier) -> Result<JournalAppend> {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis());
        let separator = if journal_needs_separator(&self.directory.join("journal.log"))? {
            "\n"
        } else {
            ""
        };
        Ok(JournalAppend {
            bytes: format!(
                "{separator}{}:{} root {timestamp}\n",
                head.segment, head.record_number as i32
            ),
            original_len: state.journal_file.metadata()?.len(),
        })
    }

    /// Single-writer operations which need to read back the staged head
    /// before publication check capacity before writing that head. The
    /// actual append is still checked under the write lock.
    pub(in crate::writer) fn check_journal_capacity(&self, head: RecordIdentifier) -> Result<()> {
        self.journal_append(&self.lock_write_state(), head)?
            .require_space()
    }

    /// For compaction only, the journal can retire its old revisions as
    /// part of publication when even one more line would exceed the cap.
    pub(crate) fn publish_compacted_head<T>(
        &self,
        expected: RecordIdentifier,
        new_head: RecordIdentifier,
        replace: impl FnOnce(&[u8], &dyn Fn() -> Result<()>) -> Result<T>,
    ) -> Result<Option<T>> {
        let mut state = self.lock_write_state();
        if state.head != expected
            || state.persisted_head != Some(expected)
            || !self.seal_archive_before_head
        {
            return Err(Error::InvalidFormat {
                details: "compaction requires a prepared session at the planned durable head"
                    .to_owned(),
            });
        }
        let entry = self.journal_append(&state, new_head)?;
        let certificate = self
            .prepare_segments(&mut state, Some(new_head))?
            .expect("prepared sessions always certify a new head");
        let outcome = if entry.fits() {
            Self::append_locked(&mut state, &entry, Some(&certificate))?;
            None
        } else {
            let recertify = || {
                self.repository_lock
                    .validate_path_identity(&self.directory)?;
                certificate.recertify()
            };
            let outcome = replace(entry.line(), &recertify)?;
            state.journal_file = open_journal_append(&self.directory.join("journal.log"), false)?;
            Some(outcome)
        };
        state.head = new_head;
        state.persisted_head = Some(new_head);
        Ok(outcome)
    }

    /// Publishes a new head only if the in-memory head still equals
    /// `expected`. Returns `Ok(false)` on conflict and an error if the
    /// candidate is not a super-root with a readable `root` child. A
    /// successful publication is durable before another caller can move
    /// or observe the new head.
    pub fn compare_and_flush_head(
        &self,
        expected: RecordIdentifier,
        new_head: RecordIdentifier,
    ) -> Result<bool> {
        if self.head() != expected {
            return Ok(false);
        }
        // A cache miss can take the write lock to read the open archive.
        // Validate outside it, then recheck the CAS in publish_if_current.
        validate_head(NodeState::new(self, new_head))?;
        self.publish_if_current(expected, new_head, None)
    }

    /// Consume the writer whose final record is the super-root. Earlier
    /// segments may already be on disk, but the recovery candidate stays
    /// in memory until both the CAS and exact journal capacity check pass.
    pub(in crate::writer) fn finish_commit(
        &self,
        expected: RecordIdentifier,
        new_head: RecordIdentifier,
        writer: RecordWriter<StoreSink<'_>>,
    ) -> Result<bool> {
        if !std::ptr::eq(writer.sink().store, self)
            || writer.current.identifier() != new_head.segment
        {
            return Err(Error::InvalidFormat {
                details: "the new super-root must be in this session's pending segment".to_owned(),
            });
        }
        self.publish_if_current(expected, new_head, Some(writer.current.finish()))
    }

    fn publish_if_current(
        &self,
        expected: RecordIdentifier,
        new_head: RecordIdentifier,
        pending: Option<BuiltSegment>,
    ) -> Result<bool> {
        let mut state = self.lock_write_state();
        if state.head != expected {
            return Ok(false);
        }
        if state.persisted_head == Some(new_head) {
            self.prepare_segments(&mut state, None)?;
        } else {
            let entry = self.journal_append(&state, new_head)?;
            entry.require_space()?;
            if let Some(segment) = pending {
                self.persist_locked(&mut state, PreparedSegment::of(segment)?)?;
            }
            let certificate = self.prepare_segments(&mut state, Some(new_head))?;
            Self::append_locked(&mut state, &entry, certificate.as_ref())?;
            state.persisted_head = Some(new_head);
        }
        state.head = new_head;
        Ok(true)
    }

    /// Flushes with Oak's durability ordering: archive fsync first, then
    /// — only when the head moved since the last flush — one appended
    /// journal line, fdatasynced. Pending segment bytes are forced to
    /// disk even when the head is unchanged, exactly like Java's
    /// `flush()`; only the journal line is conditional.
    /// If the entry would exceed the journal size limit, the in-memory
    /// head returns to the last durable head when one exists.
    pub fn flush(&self) -> Result<()> {
        self.flush_locked(&mut self.lock_write_state())
    }

    fn flush_locked(&self, state: &mut WriteState) -> Result<()> {
        let head = state.head;
        let changed = state.persisted_head != Some(head);
        let certificate = self.prepare_segments(state, changed.then_some(head))?;
        if !changed {
            return Ok(());
        }
        let entry = self.journal_append(state, head)?;
        if let Err(error) = entry.require_space() {
            if let Some(persisted_head) = state.persisted_head {
                state.head = persisted_head;
            }
            return Err(error);
        }
        Self::append_locked(state, &entry, certificate.as_ref())?;
        state.persisted_head = Some(head);
        Ok(())
    }

    fn prepare_segments(
        &self,
        state: &mut WriteState,
        head: Option<RecordIdentifier>,
    ) -> Result<Option<FinalizedSessionCertificate>> {
        if let (Some(cause), true) = (&state.rotation_failure, head.is_some()) {
            return Err(Error::InvalidFormat {
                details: format!(
                    "an archive of this session could not be finished ({cause}); the session publishes no further head"
                ),
            });
        }
        let finalized_session_certificate = if self.seal_archive_before_head && head.is_some() {
            // Cleanup is an offline maintenance transaction. Its newly
            // checkpoint-free head must never become durable while its TAR
            // still lacks graph/catalog/index trailers. Consume and fully
            // close the writer, persist the directory entry, then traverse
            // the exact head through fresh on-disk archive readers.
            self.finish_open_archive(state)?;
            sync_directory_strict(&self.directory)?;
            self.directory_needs_sync
                .store(false, std::sync::atomic::Ordering::Release);
            let certificate = self.validate_finalized_session(head)?;
            #[cfg(test)]
            certificate.substitute_first_path_if_armed("checkpoint.tar-durable-before-journal")?;
            #[cfg(test)]
            crate::writer::fault_injection::crash_if_armed("checkpoint.tar-durable-before-journal");
            Some(certificate)
        } else if let Some(tar_writer) = &mut state.tar_writer {
            tar_writer.flush()?;
            None
        } else {
            None
        };
        if head.is_some()
            && self
                .directory_needs_sync
                .load(std::sync::atomic::Ordering::Acquire)
        {
            sync_directory_strict(&self.directory)?;
            self.directory_needs_sync
                .store(false, std::sync::atomic::Ordering::Release);
        }
        Ok(finalized_session_certificate)
    }

    fn append_locked(
        state: &mut WriteState,
        entry: &JournalAppend,
        finalized_session_certificate: Option<&FinalizedSessionCertificate>,
    ) -> Result<()> {
        #[cfg(test)]
        invoke_flush_recertify_hook(FlushRecertifyHookPoint::BeforeJournalWrite);
        if let Some(certificate) = finalized_session_certificate {
            certificate.recertify()?;
        }
        if let Err(error) = append_journal_entry(
            &mut state.journal_file,
            entry.bytes.as_bytes(),
            finalized_session_certificate,
        ) {
            if rollback_journal_append(&mut state.journal_file, entry.original_len).is_err() {
                state.persisted_head = None;
            }
            return Err(error);
        }
        Ok(())
    }
}
