//! Destination checks shared by backup and restore.

use std::fs;
use std::path::{Component, Path, PathBuf};

use super::{Error, ProgressObserver, RecordIdentifier, Repository, RepositoryLock, Result};
use crate::tooling::output_directory::refuse_output_inside_repository;

// Use the directory itself, independent of whether repo.lock exists.
#[cfg(unix)]
pub(super) type DirectoryIdentity = (u64, u64);
#[cfg(not(unix))]
pub(super) type DirectoryIdentity = std::path::PathBuf;

pub(super) fn directory_identity(path: &Path) -> std::io::Result<DirectoryIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::metadata(path)?;
        Ok((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    fs::canonicalize(path)
}

fn same_repository(target: &Path) -> Error {
    Error::InvalidFormat {
        details: format!(
            "source and target directories refer to the same repository: {}",
            target.display()
        ),
    }
}

pub(super) fn validate_location(
    target: &Path,
    source_path: &Path,
    source_identity: &DirectoryIdentity,
) -> Result<()> {
    if directory_identity(target).is_ok_and(|identity| &identity == source_identity) {
        return Err(same_repository(target));
    }
    // Even a new directory in the read-only source could be interpreted as
    // an archive on its next open. Resolve aliases and missing components
    // before any directory creation.
    refuse_output_inside_repository(source_path, target)?;
    // realpath can give two paths for one directory (for example macOS
    // firmlinks). Check the ancestry of the nearest existing directory
    // after resolving symlinks and .., before creating even the first child.
    #[cfg(unix)]
    for prefix in target.ancestors() {
        let path = if prefix.as_os_str().is_empty() {
            Path::new(".")
        } else {
            prefix
        };
        let existing = match fs::canonicalize(path) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for ancestor in existing.ancestors() {
            if &directory_identity(ancestor)? == source_identity {
                return Err(Error::InvalidFormat {
                    details: format!(
                        "copy target {} is inside the repository directory",
                        target.display()
                    ),
                });
            }
        }
        break;
    }
    Ok(())
}

pub(super) struct Expectation {
    path: PathBuf,
    directory: Option<DirectoryIdentity>,
    head: Option<RecordIdentifier>,
}

fn changed() -> Error {
    Error::InvalidFormat {
        details: "the copy target changed while awaiting confirmation; rerun to confirm again"
            .to_owned(),
    }
}

impl Expectation {
    pub(super) fn capture(target: &Path, observer: &mut dyn ProgressObserver) -> Result<Self> {
        let directory = match directory_identity(target) {
            Ok(identity) => Some(identity),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let head = open_if_populated(target, observer)?
            .as_ref()
            .map(Repository::head_record_identifier);
        Ok(Self {
            path: target.to_owned(),
            directory,
            head,
        })
    }

    pub(super) fn validate_head(&self, current: Option<&Repository>) -> Result<()> {
        if self.head != current.map(Repository::head_record_identifier) {
            return Err(changed());
        }
        Ok(())
    }
}

/// Leave the decision to bootstrap a missing or empty journal to the
/// writer. Opening read-only before confirmation never creates files.
pub(super) fn open_if_populated(
    directory: &Path,
    observer: &mut dyn ProgressObserver,
) -> Result<Option<Repository>> {
    match fs::symlink_metadata(directory.join("journal.log")) {
        Ok(metadata) if metadata.is_file() && metadata.len() == 0 => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
        Ok(_) => Repository::open_regular_with_journal_limit(directory, 0, observer).map(Some),
    }
}

pub(super) fn create_and_lock(
    target: &Path,
    source: &DirectoryIdentity,
    expected: Option<&Expectation>,
) -> Result<RepositoryLock> {
    // Require the prefix through the last ".." to resolve before creating
    // anything. Otherwise create_dir_all(source/new/..) leaves a stray
    // directory in the source even if we subsequently refuse the copy.
    if let Some(prefix) = target
        .ancestors()
        .find(|path| path.components().next_back() == Some(Component::ParentDir))
        && !prefix.try_exists()?
    {
        return Err(Error::InvalidFormat {
            details: format!(
                "unresolved parent traversal in copy target {}",
                target.display()
            ),
        });
    }
    match expected {
        None => fs::create_dir_all(target)?,
        Some(expected) if target != expected.path => return Err(changed()),
        Some(Expectation {
            directory: None, ..
        }) => {
            // Only proceed if we created the directory ourselves. A concurrent
            // creator must not inherit the decision for an absent target.
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            match fs::create_dir(target) {
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(changed());
                }
                result => result?,
            }
        }
        Some(_) => {}
    }
    let identity = match directory_identity(target) {
        Err(error) if expected.is_some() && error.kind() == std::io::ErrorKind::NotFound => {
            return Err(changed());
        }
        result => result?,
    };
    if let Some(previous) = expected.and_then(|state| state.directory.as_ref())
        && previous != &identity
    {
        return Err(changed());
    }
    if &identity == source {
        return Err(same_repository(target));
    }
    let lock = RepositoryLock::acquire(target)?;
    if directory_identity(target)? != identity {
        return Err(Error::InvalidFormat {
            details: "the copy target changed while acquiring the repository lock".to_owned(),
        });
    }
    Ok(lock)
}
