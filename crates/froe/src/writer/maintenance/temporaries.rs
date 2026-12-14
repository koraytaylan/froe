//! Classifying and planning removal of the temporaries an interrupted
//! run leaves behind.

use super::manifest::manifest_upgrade_bytes;
use super::planning::{PlannedFileRemoval, file_fingerprint};
use super::recovery_backups::files_are_identical;
use crate::error::Result;
use crate::progress::ProgressObserver;
use crate::store::Repository;
use crate::tar_archive::file_name::ArchiveFileName;
use crate::writer::maintenance::journal::{
    RawJournal, RawJournalLineClassification, scan_raw_journal_file,
};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TemporaryKind {
    Journal,
    RecoveringArchive,
    Manifest,
}

pub(super) fn temporary_kind(name: &str) -> Option<TemporaryKind> {
    if matches!(name, "journal.log.compacting" | "journal.log.recovered") {
        return Some(TemporaryKind::Journal);
    }
    if let Some(counter) = name.strip_prefix("journal.log.cleaning.")
        && counter.len() == 3
        && counter.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some(TemporaryKind::Journal);
    }
    if let Some(counter) = name.strip_prefix("manifest.cleaning.")
        && counter.len() == 3
        && counter.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some(TemporaryKind::Manifest);
    }
    if let Some((archive, counter)) = name.rsplit_once(".cleaning.")
        && counter.len() == 3
        && counter.bytes().all(|byte| byte.is_ascii_digit())
        && ArchiveFileName::parse(archive).is_some()
    {
        return Some(TemporaryKind::RecoveringArchive);
    }
    name.strip_suffix(".recovering")
        .and_then(ArchiveFileName::parse)
        .map(|_| TemporaryKind::RecoveringArchive)
}

pub(super) fn plan_stale_temporaries(
    directory: &Path,
    repository: &Repository,
    canonical_journal: &RawJournal,
    warnings: &mut Vec<String>,
    observer: &mut dyn ProgressObserver,
) -> Result<Vec<PlannedFileRemoval>> {
    let canonical_records: HashSet<Vec<u8>> = canonical_journal
        .lines()
        .iter()
        .filter_map(|line| match line.classification() {
            RawJournalLineClassification::Record(_) => Some(line.content_bytes().to_vec()),
            _ => None,
        })
        .collect();
    let manifest_path = directory.join("manifest");
    let (canonical_manifest, _) = crate::store::read_manifest_bytes_and_metadata(&manifest_path)?;
    let manifest_content = std::str::from_utf8(&canonical_manifest)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let upgraded_manifest = (crate::store::parse_manifest_store_version(manifest_content)? < 2)
        .then(|| manifest_upgrade_bytes(&canonical_manifest));
    let mut planned = Vec::new();
    // Every directory entry is one step, so nothing is worth batching.
    let mut examined = crate::progress::StrideCounter::new(1);
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(kind) = temporary_kind(&name) else {
            continue;
        };
        let metadata = std::fs::symlink_metadata(entry.path())?;
        if !metadata.file_type().is_file() {
            warnings.push(format!(
                "temporary {name} is not a regular file and was retained"
            ));
            examined.advance(observer);
            continue;
        }
        let redundant = match kind {
            TemporaryKind::Journal => {
                if metadata.len() == 0 {
                    true
                } else {
                    let staging = scan_raw_journal_file(&entry.path())?;
                    !staging.lines().is_empty()
                        && staging.lines().iter().all(|line| {
                            matches!(
                                line.classification(),
                                RawJournalLineClassification::Record(_)
                            ) && canonical_records.contains(line.content_bytes())
                        })
                }
            }
            TemporaryKind::RecoveringArchive => {
                if metadata.len() == 0 {
                    true
                } else {
                    let mut identical_to_active = false;
                    for archive in repository.archives() {
                        if files_are_identical(&entry.path(), &directory.join(archive.file_name()))?
                        {
                            identical_to_active = true;
                            break;
                        }
                    }
                    identical_to_active
                }
            }
            TemporaryKind::Manifest => {
                let Some(redundant) = classify_manifest_temporary(
                    &entry.path(),
                    &name,
                    metadata.len(),
                    &canonical_manifest,
                    upgraded_manifest.as_deref(),
                    warnings,
                ) else {
                    examined.advance(observer);
                    continue;
                };
                redundant
            }
        };
        if redundant {
            planned.push(PlannedFileRemoval {
                fingerprint: file_fingerprint(OsString::from(name.as_str()), &metadata),
                file_name: name,
                bytes: metadata.len(),
            });
        } else {
            warnings.push(format!(
                "temporary {name} is not provably redundant and was retained"
            ));
        }
        // Counted once the entry has been classified, not on the way in.
        examined.advance(observer);
    }
    examined.finish(observer);
    planned.sort_by(|left, right| left.file_name.cmp(&right.file_name));
    Ok(planned)
}

fn classify_manifest_temporary(
    path: &Path,
    name: &str,
    file_len: u64,
    canonical_manifest: &[u8],
    upgraded_manifest: Option<&[u8]>,
    warnings: &mut Vec<String>,
) -> Option<bool> {
    if file_len == 0 {
        return Some(true);
    }
    let canonical_len = u64::try_from(canonical_manifest.len()).unwrap_or(u64::MAX);
    let upgraded_len =
        upgraded_manifest.map(|bytes| u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    let matches_expected_len =
        file_len == canonical_len || upgraded_len.is_some_and(|len| file_len == len);
    if !matches_expected_len {
        return Some(false);
    }
    let expected_max = upgraded_len.map_or(canonical_len, |len| canonical_len.max(len));
    let staging = match read_bounded_regular_file(path, expected_max) {
        Ok(Some(staging)) => staging,
        Ok(None) => {
            warnings.push(format!(
                "temporary {name} is not a regular file and was retained"
            ));
            return None;
        }
        Err(error) => {
            warnings.push(format!(
                "temporary {name} could not be read ({error}) and was retained"
            ));
            return None;
        }
    };
    Some(
        staging == canonical_manifest
            || upgraded_manifest.is_some_and(|upgrade| staging == upgrade),
    )
}

fn read_bounded_regular_file(path: &Path, expected_max: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read as _;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Ok(None);
    }
    let mut staging = Vec::new();
    file.take(expected_max.saturating_add(1))
        .read_to_end(&mut staging)?;
    Ok(Some(staging))
}

#[cfg(test)]
mod tests {
    use super::plan_stale_temporaries;
    use crate::progress::DiscardedProgress;
    use crate::store::Repository;
    use crate::writer::maintenance::journal::scan_raw_journal;
    use crate::writer::maintenance::test_support::*;

    #[test]
    fn directory_named_journal_log_compacting_is_retained_with_warning() {
        let directory = TestDirectory::repository("temporary-directory");
        std::fs::create_dir(directory.path.join("journal.log.compacting"))
            .expect("create directory named journal.log.compacting");

        let repository = Repository::open(&directory.path).expect("open repository");
        let journal = scan_raw_journal(&directory.path).expect("scan raw journal");
        let mut warnings = Vec::new();
        let planned = plan_stale_temporaries(
            &directory.path,
            &repository,
            &journal,
            &mut warnings,
            &mut DiscardedProgress,
        )
        .expect("plan_stale_temporaries must not fail on a directory temporary");

        assert!(
            planned.is_empty(),
            "non-regular temporary must never be planned for removal: {planned:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("journal.log.compacting")
                    && warning.contains("not a regular file")),
            "expected non-regular warning in {warnings:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_named_journal_log_compacting_is_never_followed_or_removed() {
        let directory = TestDirectory::repository("temporary-symlink");
        std::os::unix::fs::symlink(
            directory.path.join("journal.log"),
            directory.path.join("journal.log.compacting"),
        )
        .expect("create symlink named journal.log.compacting");

        let repository = Repository::open(&directory.path).expect("open repository");
        let journal = scan_raw_journal(&directory.path).expect("scan raw journal");
        let mut warnings = Vec::new();
        let planned = plan_stale_temporaries(
            &directory.path,
            &repository,
            &journal,
            &mut warnings,
            &mut DiscardedProgress,
        )
        .expect("plan_stale_temporaries must skip symlinked temporary");

        assert!(
            planned.is_empty(),
            "symlinked temporary must never be planned for removal: {planned:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("journal.log.compacting")
                    && warning.contains("not a regular file")),
            "expected non-regular warning in {warnings:?}"
        );
    }

    #[test]
    fn oversized_manifest_temporary_is_retained_without_reading_and_matching_is_planned() {
        let directory = TestDirectory::repository("temporary-manifest-oversized");
        let canonical_manifest =
            std::fs::read(directory.path.join("manifest")).expect("read manifest");
        let mut oversized = vec![b'x'; canonical_manifest.len() + 64];
        oversized[..canonical_manifest.len()].copy_from_slice(&canonical_manifest);
        std::fs::write(directory.path.join("manifest.cleaning.000"), oversized)
            .expect("write oversized manifest.cleaning.000");
        std::fs::write(
            directory.path.join("manifest.cleaning.001"),
            &canonical_manifest,
        )
        .expect("write matching manifest.cleaning.001");

        let repository = Repository::open(&directory.path).expect("open repository");
        let journal = scan_raw_journal(&directory.path).expect("scan raw journal");
        let mut warnings = Vec::new();
        let planned = plan_stale_temporaries(
            &directory.path,
            &repository,
            &journal,
            &mut warnings,
            &mut DiscardedProgress,
        )
        .expect("plan_stale_temporaries");

        let planned_names: Vec<&str> = planned.iter().map(|item| item.file_name.as_str()).collect();
        assert_eq!(planned_names, ["manifest.cleaning.001"]);
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("manifest.cleaning.000")
                    && warning.contains("not provably redundant")),
            "expected retention warning for oversized manifest temporary in {warnings:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_manifest_temporary_is_rejected_by_o_nofollow_and_never_planned() {
        let directory = TestDirectory::repository("temporary-manifest-symlink");
        let symlink_path = directory.path.join("manifest.cleaning.000");
        std::os::unix::fs::symlink(directory.path.join("manifest"), &symlink_path)
            .expect("create symlink manifest.cleaning.000");

        let err = super::read_bounded_regular_file(&symlink_path, 4096)
            .expect_err("O_NOFOLLOW must reject symlinked manifest temporary");
        assert_eq!(err.raw_os_error(), Some(libc::ELOOP));

        let repository = Repository::open(&directory.path).expect("open repository");
        let journal = scan_raw_journal(&directory.path).expect("scan raw journal");
        let mut warnings = Vec::new();
        let planned = plan_stale_temporaries(
            &directory.path,
            &repository,
            &journal,
            &mut warnings,
            &mut DiscardedProgress,
        )
        .expect("plan_stale_temporaries must skip symlinked manifest temporary");

        assert!(planned.is_empty(), "{planned:?}");
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("manifest.cleaning.000")
                    && warning.contains("not a regular file")),
            "expected non-regular warning in {warnings:?}"
        );
    }

    #[test]
    fn plan_stale_temporaries_refuses_oversized_manifest() {
        let directory = TestDirectory::repository("temporary-oversized-canonical-manifest");
        let repository = Repository::open(&directory.path).expect("open repository");
        let journal = scan_raw_journal(&directory.path).expect("scan raw journal");
        std::fs::write(directory.path.join("manifest"), vec![b'#'; 1024 * 1024 + 1])
            .expect("write oversized manifest");

        let mut warnings = Vec::new();
        let error = plan_stale_temporaries(
            &directory.path,
            &repository,
            &journal,
            &mut warnings,
            &mut DiscardedProgress,
        )
        .expect_err("oversized canonical manifest must be refused");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn plan_stale_temporaries_refuses_symlinked_manifest() {
        let directory = TestDirectory::repository("temporary-symlink-canonical-manifest");
        let repository = Repository::open(&directory.path).expect("open repository");
        let journal = scan_raw_journal(&directory.path).expect("scan raw journal");
        let outside = directory.path.join("outside-manifest");
        std::fs::write(&outside, b"store.version=2\n").expect("write outside manifest");
        let manifest_path = directory.path.join("manifest");
        std::fs::remove_file(&manifest_path).expect("remove manifest");
        std::os::unix::fs::symlink(&outside, &manifest_path).expect("symlink manifest");

        let mut warnings = Vec::new();
        let error = plan_stale_temporaries(
            &directory.path,
            &repository,
            &journal,
            &mut warnings,
            &mut DiscardedProgress,
        )
        .expect_err("symlinked canonical manifest must be refused");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
    }
}
