//! Verification and timestamp refresh of existing content-addressed records.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::time::SystemTime;

use crate::error::{Error, Result};
use crate::sha256::{Sha256, lower_hex};

use super::{ACCESS_TIME_RESOLUTION, VerifiedRecord, open_nofollow, stream, with_path};

/// Whether a record is already at `target`: a regular file of `length`
/// bytes whose SHA-256 matches its name, its modification time advanced
/// as `FileDataStore.addRecord` does. A corrupt record or link is refused.
pub(super) fn existing_record(target: &Path, length: u64) -> Result<bool> {
    let metadata = match std::fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(with_path(target, &error)),
    };
    require_record_metadata(target, &metadata, length)?;
    let mut file = open_nofollow(target).map_err(|error| with_path(target, &error))?;
    let opened = file.metadata().map_err(|error| with_path(target, &error))?;
    require_record_metadata(target, &opened, length)?;
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::InvalidFormat {
            details: format!("{} has no data-store record name", target.display()),
        })?;
    // Oak checks only the length. A same-length corrupt record must not
    // become the content of a newly published binary.
    verify_record_digest(target, &mut file, name, length)?;
    let current = std::fs::symlink_metadata(target).map_err(|error| with_path(target, &error))?;
    require_record_metadata(target, &current, length)?;
    let verified = VerifiedRecord::from_metadata(target.to_owned(), &opened);
    if !verified.matches_metadata(&current) {
        return Err(Error::InvalidFormat {
            details: format!("{} changed identity during verification", target.display()),
        });
    }
    let touched = SystemTime::now() + ACCESS_TIME_RESOLUTION;
    if current.modified().is_ok_and(|modified| modified < touched) {
        // A record froe cannot touch is one garbage collection cannot
        // delete either (`FileDataStore.setLastModified`).
        match file.set_modified(touched) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {}
            Err(error) => return Err(with_path(target, &error)),
        }
    }
    Ok(true)
}

/// Checks the metadata both before and after opening an existing record.
fn require_record_metadata(target: &Path, metadata: &std::fs::Metadata, length: u64) -> Result<()> {
    if !metadata.file_type().is_file() {
        return Err(Error::InvalidFormat {
            details: format!(
                "{} is not a regular file; froe follows no link outside the data store",
                target.display()
            ),
        });
    }
    if metadata.len() != length {
        return Err(Error::InvalidFormat {
            details: format!(
                "SHA-256 collision: {} holds {} bytes, not {length}",
                target.display(),
                metadata.len()
            ),
        });
    }
    Ok(())
}

/// Checks the exact length and SHA-256 name of a record opened at its
/// beginning, reading at most its expected length plus one byte.
pub(crate) fn verify_record_digest(
    target: &Path,
    file: &mut File,
    name: &str,
    length: u64,
) -> Result<()> {
    let mut sha = Sha256::new();
    let read = stream(&mut file.take(length.saturating_add(1)), |chunk| {
        sha.update(chunk);
        Ok(())
    })
    .map_err(|error| match error {
        Error::InputOutput(error) => with_path(target, &error),
        other => other,
    })?;
    if read != length {
        return Err(Error::InvalidFormat {
            details: format!(
                "SHA-256 collision: {} yielded {read} bytes, not {length}",
                target.display()
            ),
        });
    }
    let actual = lower_hex(&sha.finish());
    if actual != name {
        return Err(Error::InvalidFormat {
            details: format!(
                "SHA-256 collision: {} has digest {actual}, expected {name}",
                target.display()
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "data_store_existing_tests.rs"]
mod tests;
