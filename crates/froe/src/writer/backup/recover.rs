//! Rebuilding a journal from the newest consistent super-root the scan
//! found, keeping whatever journal was there as a backup.

use super::{
    ArchiveSet, Candidate, DiscardedProgress, Error, Path, ProgressObserver, RecordIdentifier,
    RepositoryLock, Result, Step, WorkUnit, Write, collect_super_root_candidates,
    is_fully_consistent, signed_uuid_key,
};
use crate::journal::MAX_JOURNAL_BYTES;

/// The outcome of a journal recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryOutcome {
    /// The record identifier the journal was recovered to.
    pub recovered_head: RecordIdentifier,
    /// How many candidate super-roots were found.
    pub candidates_examined: usize,
    /// The path the previous journal was backed up to, when one existed.
    pub previous_journal_backup: Option<std::path::PathBuf>,
}

/// Rebuilds `journal.log` from the segments on disk. Scans every data
/// segment for super-root candidates, verifies the newest one is fully
/// traversable, and rewrites the journal with the surviving candidates
/// oldest first, so the verified head is the last (winning) line. Backs
/// up any existing journal to `journal.log.bak.NNN`.
///
/// Deliberate deviation from Java, which refuses to recover unless the
/// existing journal already has a resolvable line: this recovery also
/// works when `journal.log` is missing or fully unresolvable — the
/// candidates come from the segments, not the journal, and the newest
/// one must still pass the full consistency gate before anything is
/// written.
pub fn recover_journal(directory: &Path) -> Result<RecoveryOutcome> {
    recover_journal_with_progress(directory, &mut DiscardedProgress)
}

/// Recovers exactly like [`recover_journal`], reporting the candidate
/// scan and the consistency probe to `observer`.
pub fn recover_journal_with_progress(
    directory: &Path,
    observer: &mut dyn ProgressObserver,
) -> Result<RecoveryOutcome> {
    // Deliberate deviation from Java, which recovers locklessly: hold the
    // exclusive repository lock for the whole recovery, so a running AEM
    // instance can never append to a journal this function is about to
    // replace. Strictly safer — the tool fails fast instead of losing the
    // instance's subsequent commits.
    let _repository_lock = RepositoryLock::acquire(directory)?;

    // A read-only view of every archive, opened without needing a
    // resolvable journal.
    let archives =
        crate::store::open_regular_archives_no_follow_with_progress(directory, observer)?;
    let provider = ArchiveSet::new(archives);
    let mut candidates = collect_super_root_candidates(&provider, observer);
    let candidates_examined = candidates.len();

    // Order candidates newest first — the exact reverse of Oak's
    // ascending sort (timestamp, then segment UUID compared as signed
    // halves like Java's UUID.compareTo, then record number), which Oak
    // then iterates backwards from the newest.
    candidates.sort_by(|first, second| {
        second
            .timestamp_milliseconds
            .cmp(&first.timestamp_milliseconds)
            .then_with(|| signed_uuid_key(second.record).cmp(&signed_uuid_key(first.record)))
            .then_with(|| second.record.record_number.cmp(&first.record.record_number))
    });

    // Take the newest fully consistent candidate. Consistency is checked
    // lazily in newest-first order — with Oak's shared corrupt-path
    // memory: a path found corrupt at a newer candidate is re-probed at
    // every older one and must exist and pass a shallow check there, so
    // a candidate that merely *predates* the corrupted node is rejected
    // exactly as Java rejects it. Matching Oak, only the inconsistent
    // newest suffix is dropped: the surviving older candidates are
    // written below the verified head, unverified, as the fallback lines
    // head resolution skips to when a segment of the last line later
    // goes missing.
    let mut corrupt_memory: Vec<String> = Vec::new();
    observer.step_began(
        &Step::new("probing candidates for consistency", WorkUnit::Revisions)
            .with_total(crate::progress::count(candidates_examined)),
    );
    let consistent_position = candidates
        .iter()
        .enumerate()
        .position(|(probed, candidate)| {
            observer.step_advanced(crate::progress::count(probed));
            is_fully_consistent(&provider, candidate.record, &mut corrupt_memory)
        });
    // Every candidate up to and including the accepted one was probed;
    // without a match, all of them were.
    observer.step_advanced(crate::progress::count(
        consistent_position.map_or(candidates_examined, |position| position + 1),
    ));
    observer.step_ended();
    let consistent_position = consistent_position.ok_or_else(|| Error::InvalidFormat {
        details: format!(
            "no consistent super-root found among {candidates_examined} candidates in {}",
            directory.display()
        ),
    })?;
    let survivors = &candidates[consistent_position..];
    let recovered_head = survivors[0].record;

    let previous_journal_backup = back_up_existing_journal(directory)?;
    // The backup is a copy and the new journal arrives by atomic rename,
    // so `journal.log` exists — old or new — at every moment. On failure,
    // the backup copy is removed only when the recovered journal was *not*
    // installed; after a successful rename the copy is the sole
    // pre-recovery journal and must survive.
    let mut installed = false;
    if let Err(error) =
        write_recovered_journal(directory, survivors, &mut installed, MAX_JOURNAL_BYTES)
    {
        if !installed && let Some(backup_path) = &previous_journal_backup {
            let _ = std::fs::remove_file(backup_path);
        }
        return Err(error);
    }

    Ok(RecoveryOutcome {
        recovered_head,
        candidates_examined,
        previous_journal_backup,
    })
}

/// Opens a new file exclusively (`create_new(true)` + `O_NOFOLLOW` on Unix)
/// so symlinks — including dangling ones — are never followed or overwritten.
fn open_exclusive_new_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// Opens an existing regular file read-only without following symlinks.
fn open_regular_readonly(path: &Path) -> Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(Error::InvalidFormat {
            details: format!("{} is not a regular file", path.display()),
        });
    }
    Ok(file)
}

/// Backs up an existing `journal.log` to the first free
/// `journal.log.bak.NNN` (000–999). Deliberate deviation from Java's
/// plain rename: the backup is a *copy*, so `journal.log` never
/// disappears — the recovered journal later replaces it atomically.
pub(crate) fn back_up_existing_journal(directory: &Path) -> Result<Option<std::path::PathBuf>> {
    let journal_path = directory.join("journal.log");
    match std::fs::symlink_metadata(&journal_path) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => {
            return Err(Error::InvalidFormat {
                details: format!("{} is not a regular file", journal_path.display()),
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    for counter in 0..1000 {
        let backup = directory.join(format!("journal.log.bak.{counter:03}"));
        if std::fs::symlink_metadata(&backup).is_ok() {
            continue;
        }
        let mut destination = match open_exclusive_new_file(&backup) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        let mut copy_and_sync = || -> Result<()> {
            let mut source = open_regular_readonly(&journal_path)?;
            std::io::copy(&mut source, &mut destination)?;
            destination.sync_all()?;
            Ok(())
        };
        if let Err(error) = copy_and_sync() {
            drop(destination);
            let _ = std::fs::remove_file(&backup);
            return Err(error);
        }
        return Ok(Some(backup));
    }
    Err(Error::InvalidFormat {
        details: "all journal backup names (000-999) are taken".to_owned(),
    })
}

fn create_recovery_staging_file(directory: &Path) -> Result<(std::path::PathBuf, std::fs::File)> {
    let primary = directory.join("journal.log.recovered");
    if std::fs::symlink_metadata(&primary).is_err() {
        match open_exclusive_new_file(&primary) {
            Ok(file) => return Ok((primary, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    for counter in 0..1000 {
        let candidate = directory.join(format!("journal.log.recovered.{counter:03}"));
        if std::fs::symlink_metadata(&candidate).is_ok() {
            continue;
        }
        match open_exclusive_new_file(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::InvalidFormat {
        details: "all journal recovery staging names (000-999) are taken".to_owned(),
    })
}

/// Writes the recovered journal: the surviving candidates oldest first,
/// each line `<uuid>:<record-number> root <segment-info-timestamp>`,
/// exactly as Oak's recovery writes them. The file is assembled beside
/// the journal, fsynced, renamed into place atomically, and the
/// directory entry is fsynced — Java fsyncs nothing here; a crash can
/// therefore never leave the store without a journal.
fn write_recovered_journal(
    directory: &Path,
    survivors: &[Candidate],
    installed: &mut bool,
    max_bytes: u64,
) -> Result<()> {
    let (temporary_path, mut file) = create_recovery_staging_file(directory)?;
    let write_and_rename = || -> Result<()> {
        let mut remaining = max_bytes;
        for candidate in survivors.iter().rev() {
            let line = format!(
                "{}:{} root {}\n",
                candidate.record.segment,
                candidate.record.record_number as i32,
                candidate.timestamp_milliseconds
            );
            remaining =
                remaining
                    .checked_sub(line.len() as u64)
                    .ok_or_else(|| Error::InvalidFormat {
                        details: format!(
                            "recovered journal.log would exceed maximum size of {max_bytes} bytes"
                        ),
                    })?;
            file.write_all(line.as_bytes())?;
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary_path, directory.join("journal.log"))?;
        Ok(())
    };
    if let Err(error) = write_and_rename() {
        let _ = std::fs::remove_file(&temporary_path);
        return Err(error);
    }
    *installed = true;
    crate::writer::store_writer::sync_directory_strict(directory)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::recover_journal;
    use crate::writer::backup::test_support::{TestDirectory, assert_content, populate};

    #[test]
    fn recover_journal_rebuilds_a_deleted_journal() {
        let directory = TestDirectory::new("recover");
        populate(&directory.path);

        // Delete the journal, then recover it from the segments.
        std::fs::remove_file(directory.path.join("journal.log")).expect("remove journal");
        let outcome = recover_journal(&directory.path).expect("recover");
        assert!(outcome.candidates_examined >= 1);

        // The store reads back with content intact.
        assert_content(&directory.path, "Backup Source");
    }

    #[test]
    fn recover_journal_backs_up_a_corrupt_journal() {
        let directory = TestDirectory::new("recover-backup");
        populate(&directory.path);

        std::fs::write(
            directory.path.join("journal.log"),
            "garbage-with-no-space\n",
        )
        .expect("corrupt journal");
        let outcome = recover_journal(&directory.path).expect("recover");
        assert!(
            outcome.previous_journal_backup.is_some(),
            "the corrupt journal is backed up"
        );
        assert!(directory.path.join("journal.log.bak.000").exists());
        assert_content(&directory.path, "Backup Source");
    }

    #[test]
    fn recover_journal_requires_the_repository_lock() {
        let directory = TestDirectory::new("recover-locked");
        populate(&directory.path);
        let held_lock =
            crate::writer::repository_lock::RepositoryLock::acquire(&directory.path).expect("lock");
        assert!(
            recover_journal(&directory.path).is_err(),
            "recovery must refuse to run while another process holds repo.lock"
        );
        drop(held_lock);
        recover_journal(&directory.path).expect("recovery succeeds once the lock is free");
    }

    #[cfg(unix)]
    #[test]
    fn recover_journal_never_follows_or_overwrites_dangling_symlinks() {
        let directory = TestDirectory::new("recover-dangling-symlinks");
        populate(&directory.path);
        std::fs::write(
            directory.path.join("journal.log"),
            "garbage-with-no-space\n",
        )
        .expect("corrupt journal");

        let bak_target = directory.path.join("bak-victim.txt");
        let bak_symlink = directory.path.join("journal.log.bak.000");
        std::os::unix::fs::symlink(&bak_target, &bak_symlink).expect("dangling bak symlink");

        let staging_target = directory.path.join("recovered-victim.txt");
        let staging_symlink = directory.path.join("journal.log.recovered");
        std::os::unix::fs::symlink(&staging_target, &staging_symlink)
            .expect("dangling staging symlink");

        let outcome = recover_journal(&directory.path).expect("recover");
        assert_eq!(
            outcome.previous_journal_backup.as_deref(),
            Some(directory.path.join("journal.log.bak.001").as_path()),
            "must skip dangling journal.log.bak.000 symlink and use .001"
        );
        assert!(
            !bak_target.exists(),
            "dangling journal.log.bak.000 symlink target must never be created"
        );
        assert!(
            !staging_target.exists(),
            "dangling journal.log.recovered symlink target must never be created"
        );
        assert!(
            std::fs::symlink_metadata(&bak_symlink)
                .expect("bak symlink metadata")
                .file_type()
                .is_symlink(),
            "journal.log.bak.000 symlink must remain untouched"
        );
        assert!(
            std::fs::symlink_metadata(&staging_symlink)
                .expect("staging symlink metadata")
                .file_type()
                .is_symlink(),
            "journal.log.recovered symlink must remain untouched"
        );
        assert_content(&directory.path, "Backup Source");
    }

    #[test]
    fn recovered_journal_size_limit_applies_to_the_whole_replacement() {
        let directory = TestDirectory::new("recover-size-limit");
        populate(&directory.path);
        let path = directory.path.join("journal.log");
        let original = std::fs::read(&path).expect("read journal");
        let entry = &crate::journal::parse_journal_bytes(&original).expect("parse journal")[0];
        let record = entry.record_identifier().expect("original head");
        let candidates = [123, 42].map(|timestamp_milliseconds| super::Candidate {
            record,
            timestamp_milliseconds,
        });
        let revision = &entry.revision_text;
        let expected = format!("{revision} root 42\n{revision} root 123\n");
        let size = expected.len() as u64;
        let mut installed = false;
        let error =
            super::write_recovered_journal(&directory.path, &candidates, &mut installed, size - 1)
                .expect_err("second line would put us one byte over");
        assert!(matches!(error, crate::error::Error::InvalidFormat { .. }));
        assert!(!installed);
        assert!(!directory.path.join("journal.log.recovered").exists());
        assert_eq!(std::fs::read(&path).expect("unchanged journal"), original);
        assert_content(&directory.path, "Backup Source");

        super::write_recovered_journal(&directory.path, &candidates, &mut installed, size)
            .expect("exact fit");
        assert!(installed);
        assert_eq!(
            std::fs::read_to_string(&path).expect("replacement"),
            expected
        );
        assert_content(&directory.path, "Backup Source");
    }

    #[test]
    fn write_recovered_journal_cleans_up_staging_file_on_rename_error() {
        let directory = TestDirectory::new("recover-staging-cleanup");
        populate(&directory.path);
        // Replacing journal.log with a non-empty directory forces rename() to fail.
        std::fs::remove_file(directory.path.join("journal.log")).expect("remove journal");
        std::fs::create_dir_all(directory.path.join("journal.log/nonempty"))
            .expect("create blocking directory at journal.log");

        let candidate = crate::writer::backup::Candidate {
            record: crate::segment::record::RecordIdentifier::new(
                crate::segment::identifier::SegmentIdentifier::new(1, 2),
                0,
            ),
            timestamp_milliseconds: 123,
        };
        let mut installed = false;
        let error = super::write_recovered_journal(
            &directory.path,
            &[candidate],
            &mut installed,
            super::MAX_JOURNAL_BYTES,
        )
        .expect_err("rename over directory must fail");
        let _ = error;
        assert!(!installed);
        assert!(
            std::fs::symlink_metadata(directory.path.join("journal.log.recovered")).is_err(),
            "staging file must be cleaned up when write_recovered_journal fails"
        );
    }

    #[cfg(unix)]
    #[test]
    fn recover_journal_with_progress_refuses_symlinked_archive() {
        let directory = TestDirectory::new("recover-symlinked-archive");
        populate(&directory.path);

        let journal_path = directory.path.join("journal.log");
        let original_journal = std::fs::read(&journal_path).expect("read original journal");
        let archive_bytes =
            std::fs::read(directory.path.join("data00000a.tar")).expect("read data00000a.tar");
        let outside_archive = directory.path.join("outside.tar");
        std::fs::write(&outside_archive, &archive_bytes).expect("write outside archive");
        std::os::unix::fs::symlink(&outside_archive, directory.path.join("data00000b.tar"))
            .expect("symlink data00000b.tar");

        let mut observer = crate::progress::DiscardedProgress;
        let error = super::recover_journal_with_progress(&directory.path, &mut observer)
            .expect_err("recover_journal_with_progress must refuse a symlinked archive");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
        assert_eq!(
            std::fs::read(&journal_path).expect("read journal after refusal"),
            original_journal,
            "journal.log must not be modified when archive validation fails"
        );
    }
}
