//! Destination checks shared by backup and restore.

use std::fs;
use std::path::{Component, Path};

use super::{Error, RepositoryLock, Result};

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

pub(super) fn create_and_lock(target: &Path, source: &DirectoryIdentity) -> Result<RepositoryLock> {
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
    fs::create_dir_all(target)?;
    let identity = directory_identity(target)?;
    if &identity == source {
        return Err(Error::InvalidFormat {
            details: format!(
                "source and target directories refer to the same repository: {}",
                target.display()
            ),
        });
    }
    let lock = RepositoryLock::acquire(target)?;
    if directory_identity(target)? != identity {
        return Err(Error::InvalidFormat {
            details: "the copy target changed while acquiring the repository lock".to_owned(),
        });
    }
    Ok(lock)
}
