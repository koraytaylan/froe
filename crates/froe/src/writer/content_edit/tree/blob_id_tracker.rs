//! The local blob-id tracker Oak keeps beside a shared data store
//! (`docs/analysis/write-registration-and-blobs.md` §6.7), appended as
//! `DataStoreBlobStore.updateTracker` appends it.
//!
//! * **When Oak tracks.** `SegmentNodeStoreRegistrar` adds a
//!   `BlobIdTracker` when the blob store is a `SharedDataStore` of type
//!   `SHARED` — an `OakFileDataStore` is — and `blobTrackSnapshotIntervalInSecs`
//!   is positive; the tracker creates `blobids/` under the repository home
//!   (`forceMkdir`). `writeBlob` then hands it every id that is not an
//!   in-memory `0x` id, a deduplicated record's included.
//! * **Where.** `SegmentNodeStoreService` places the segment store at
//!   `new File(getRepositoryHome(), "segmentstore")`, so the repository
//!   home is the parent of a directory named `segmentstore`, and the
//!   tracker's directory is its sibling `blobids`. froe appends only when
//!   that directory exists — the instance ran with a tracker — and the
//!   store has `/:clusterConfig/:clusterId` (`ClusterRepositoryInfo`), the
//!   repository id the tracker's files are named by.
//! * **The format** (`BlobIdTracker.BlobIdStore`): UTF-8 text, one id per
//!   line (`BufferedWriter.newLine`; froe writes `\n`, which every reader
//!   there — `LineIterator`, `FileIOUtils.sort` — splits on). A running
//!   tracker appends to `blob-<id>.<millis>.gen.process` and renames it to
//!   `blob-<id>.<millis>.gen` when closed; at the next start every
//!   `blob*.gen*` file not ending in `.process` is a generation the next
//!   snapshot merges into `blob-<id>.refs`. froe — which holds the
//!   repository lock, so no tracker is open — writes its ids as one closed
//!   generation, through a temporary name no tracker filter matches, then
//!   an atomic rename.
//!
//! The ids are written after the data store's records are durable and
//! before the head moves: a batch that fails later leaves ids of
//! unreferenced records, which data store garbage collection then collects
//! — the tracker lists candidates, never what must be kept.
//! `updateTracker` logs a failure and carries on, and so does froe: the
//! tracker is an optimisation of garbage collection, not part of the
//! commit.

use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyValue;
use crate::error::Result;

/// The segment store's directory name under the repository home.
const SEGMENT_STORE: &str = "segmentstore";
/// `BlobIdTracker.datastoreMeta`.
const TRACKER_DIRECTORY: &str = "blobids";
/// `ClusterRepositoryInfo.CLUSTER_CONFIG_NODE` and `CLUSTER_ID_PROP`.
const CLUSTER_CONFIG: &str = ":clusterConfig";
const CLUSTER_IDENTIFIER: &str = ":clusterId";

/// Writes `identifiers` (the `0x` ones skipped) as a closed generation of
/// the tracker of the segment store at `segment_store`, whose content root
/// is `content_root`, named for `now` (epoch milliseconds). Returns the
/// file written; `None` when the layout shows no tracker or nothing is to
/// be tracked.
pub(crate) fn track_blob_identifiers<'identifier>(
    segment_store: &Path,
    content_root: &NodeState<'_>,
    identifiers: impl IntoIterator<Item = &'identifier str>,
    now: i64,
) -> Result<Option<PathBuf>> {
    let tracked: Vec<&str> = identifiers
        .into_iter()
        .filter(|identifier| !identifier.starts_with("0x"))
        .collect();
    if tracked.is_empty() {
        return Ok(None);
    }
    let Some(directory) = tracker_directory(segment_store) else {
        return Ok(None);
    };
    let Some(repository) = repository_identifier(content_root)? else {
        return Ok(None);
    };
    let mut text = String::new();
    for identifier in tracked {
        text.push_str(identifier);
        text.push('\n');
    }
    write_generation(&directory, &repository, now, text.as_bytes()).map(Some)
}

/// `<repository home>/blobids` when the segment store sits in Oak's
/// layout and the directory exists (not through a symbolic link).
fn tracker_directory(segment_store: &Path) -> Option<PathBuf> {
    if segment_store.file_name()? != SEGMENT_STORE {
        return None;
    }
    let directory = segment_store.parent()?.join(TRACKER_DIRECTORY);
    std::fs::symlink_metadata(&directory)
        .ok()
        .filter(std::fs::Metadata::is_dir)
        .map(|_| directory)
}

/// `ClusterRepositoryInfo.getId`: the `STRING` `:clusterId` of
/// `/:clusterConfig`.
fn repository_identifier(content_root: &NodeState<'_>) -> Result<Option<String>> {
    let Some(config) = content_root.child_node(CLUSTER_CONFIG)? else {
        return Ok(None);
    };
    Ok(
        match config
            .property(CLUSTER_IDENTIFIER)?
            .map(|property| property.values)
        {
            // The id names a file: one that could leave the directory is not
            // an id Oak generated (a UUID).
            Some(PropertyValues::Single(PropertyValue::String(identifier)))
                if !identifier.is_empty()
                    && identifier
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric() || character == '-') =>
            {
                Some(identifier)
            }
            _ => None,
        },
    )
}

/// `blob-<repository>.<millis>.gen`, the first `millis` from `now` not
/// taken, written fsynced under a temporary name and linked into place.
fn write_generation(directory: &Path, repository: &str, now: i64, bytes: &[u8]) -> Result<PathBuf> {
    let temporary = directory.join(format!(
        "froe-{}{}.tmp",
        crate::writer::identifier_generator::random_u32(),
        crate::writer::identifier_generator::random_u32()
    ));
    let placed = place_generation(directory, &temporary, repository, now, bytes);
    let removed = match std::fs::remove_file(&temporary) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    };
    let target = placed?;
    removed?;
    crate::writer::store_writer::sync_directory_strict(directory)?;
    Ok(target)
}

/// Writes `bytes` to `temporary` and publishes it as the first free
/// generation name: a hard link, which never replaces a generation, or a
/// rename where links are unsupported.
fn place_generation(
    directory: &Path,
    temporary: &Path,
    repository: &str,
    now: i64,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    let mut millis = now;
    loop {
        let target = directory.join(format!("blob-{repository}.{millis}.gen"));
        match std::fs::hard_link(temporary, &target) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) if error.kind() == ErrorKind::Unsupported && !target.exists() => {
                std::fs::rename(temporary, &target)?;
                return Ok(target);
            }
            Err(error) if error.kind() == ErrorKind::Unsupported => {}
            Err(error) => return Err(error),
        }
        millis = millis.saturating_add(1);
    }
}
