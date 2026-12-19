//! Check the metadata sources of an edit, reindex or import against an
//! already open snapshot. A preview can warn even on a read-only host.
//! Locked preparation repeats the authoritative archive selection after
//! planning, before any records are written.

#[cfg(unix)]
use super::{ApplyCredentials, Error, Path, metadata_issue_for_path, possible_created_group_ids};
use crate::error::Result;
use crate::store::Repository;

pub(crate) fn apply_warning(repository: &Repository) -> Option<String> {
    #[cfg(unix)]
    let readiness = super::validate_apply_identity(repository.directory())
        .and_then(|()| check_snapshot_metadata(repository));
    #[cfg(not(unix))]
    let readiness = super::validate_apply_environment(repository.directory());
    readiness.err().map(|error| {
        format!("apply preflight failed on this host ({error}). Resolve this before applying.")
    })
}

#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
pub(crate) fn check_snapshot_metadata(repository: &Repository) -> Result<()> {
    super::super::gate_observation::record("check_snapshot_metadata", repository.directory());
    #[cfg(unix)]
    {
        check_sources(
            repository.directory(),
            repository.archives(),
            &super::current_apply_credentials()?,
        )
    }
    #[cfg(not(unix))]
    {
        Ok(())
    }
}

#[cfg(unix)]
pub(super) fn check_sources(
    directory: &Path,
    archives: &[crate::tar_archive::TarArchiveReader],
    credentials: &ApplyCredentials,
) -> Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    let directory_metadata = std::fs::symlink_metadata(directory)?;
    let possible_created_gids = possible_created_group_ids(
        directory_metadata.gid(),
        directory_metadata.permissions().mode(),
        credentials,
    );

    let mut sources = Vec::with_capacity(2);
    let manifest_path = directory.join("manifest");
    match std::fs::symlink_metadata(&manifest_path) {
        Ok(metadata)
            if metadata.file_type().is_file()
                && crate::store::read_manifest_store_version(&manifest_path)? < 2 =>
        {
            sources.push((manifest_path, metadata));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    // The first active archive, which is what `open_prepared` reads its
    // metadata from. A store with no archive has no archive metadata source.
    if let Some(archive) = archives.first() {
        let path = directory.join(archive.file_name());
        let metadata = std::fs::symlink_metadata(&path)?;
        sources.push((path, metadata));
    }

    for (path, metadata) in sources {
        if let Some(details) =
            metadata_issue_for_path(&path, &metadata, &possible_created_gids, credentials)
        {
            return Err(Error::InvalidFormat {
                details: format!("{details}; conservatively refusing before any record is written"),
            });
        }
    }
    Ok(())
}
