//! Admission checks for writes based on existing content.

use super::{Error, Path, RecordIdentifier, Result, WritableRepository, validate_head};
use crate::progress::ProgressObserver;
use crate::store::Repository;

#[derive(Clone, Copy)]
pub(super) enum OpenMode {
    BootstrapAllowed,
    Existing(Option<RecordIdentifier>),
    Confirmed(RecordIdentifier),
}

impl OpenMode {
    pub(super) fn validate(self, directory: &Path) -> Result<Option<RecordIdentifier>> {
        if matches!(self, Self::BootstrapAllowed) {
            return Ok(None);
        }
        let repository = Repository::open_regular_with_journal_limit(
            directory,
            0,
            &mut crate::DiscardedProgress,
        )?;
        let head = repository.head_record_identifier();
        if let Self::Confirmed(expected) | Self::Existing(Some(expected)) = self
            && head != expected
        {
            return Err(Error::InvalidFormat {
                details: format!(
                    "checkpoint base changed from {expected} to {head} before opening for writing"
                ),
            });
        }
        if matches!(self, Self::Existing(_)) && !repository.has_complete_journal_tip() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "refusing checkpoint changes from head {} because the journal tip is unresolved or incomplete. Inspect the journal and use --allow-older-head only after verifying the selected revision",
                    repository.head_journal_entry().revision_text
                ),
            });
        }
        validate_head(repository.head())?;
        Ok(Some(head))
    }
}

impl WritableRepository {
    /// Ordinary edits and index builds require a complete, resolved journal
    /// tip. Journal maintenance has its own explicit recovery plan.
    pub(crate) fn require_current_head(repository: &Repository) -> Result<()> {
        if !repository.has_complete_journal_tip() {
            let head_description = if repository.head_requires_confirmation() {
                "older head"
            } else {
                "head"
            };
            return Err(Error::InvalidFormat {
                details: format!(
                    "refusing to publish from {head_description} {} because the journal ends with unresolved or incomplete data. Inspect the journal and repair the store first",
                    repository.head_journal_entry().revision_text,
                ),
            });
        }
        Ok(())
    }

    /// Opens an existing store for writing, requiring a complete journal tip.
    /// A missing or empty journal is refused before creating a lock file.
    /// Normal writable startup, including archive recovery, still applies.
    pub fn open_existing_with_progress(
        directory: &Path,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Self::open_existing(directory, observer, OpenMode::Existing(None))
    }

    /// Opens an existing store only if the complete newest journal entry still
    /// resolves to the expected revision. A torn tail or fallback is refused
    /// even if the selected record is unchanged.
    pub fn open_current_at_with_progress(
        directory: &Path,
        expected: RecordIdentifier,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Self::open_existing(directory, observer, OpenMode::Existing(Some(expected)))
    }

    /// Explicitly accepts a particular resolved revision, even if the journal
    /// tip is incomplete or newer entries are unavailable. Rechecks it under
    /// the writer lock before writable startup. A different revision is always
    /// refused.
    pub fn open_existing_at_with_progress(
        directory: &Path,
        expected: RecordIdentifier,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Self::open_existing(directory, observer, OpenMode::Confirmed(expected))
    }

    fn open_existing(
        directory: &Path,
        observer: &mut dyn ProgressObserver,
        mode: OpenMode,
    ) -> Result<Self> {
        // Avoid leaving even repo.lock in an empty directory. The actual
        // journal and archive checks run under the lock in open_store.
        let journal = directory.join("journal.log");
        match std::fs::symlink_metadata(&journal) {
            Ok(metadata) if metadata.is_file() && metadata.len() > 0 => {}
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {
                return Err(Error::InvalidFormat {
                    details: format!(
                        "expected an existing store with a nonempty regular journal at {}",
                        journal.display()
                    ),
                });
            }
        }
        // A new lock file is itself a mutation. If there is no existing
        // lock, prove eligibility before creating one. Repeat under the
        // lock, since a live writer can change the head between opens.
        if !directory.join("repo.lock").try_exists()? {
            mode.validate(directory)?;
        }
        Self::open_store(directory, observer, mode)
    }
}
