//! Recovering an archive number whose newest generation cannot be
//! opened, by scanning the segments still readable in it.

use super::file_identity::{FileAccess, open_regular_file_no_follow, preserve_file_metadata};
use super::providers::ArchiveSegmentsProvider;
use super::providers::read_blob_identifiers;
use super::repair::{AuthorizeVersionTwoWrite, VersionTwoAlreadyEstablished};
use super::startup::install_target_generation;
use crate::content::provider::SegmentProvider as _;
use crate::error::{Error, Result};
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::parsed_segment::ParsedSegment;
use crate::tar_archive::archive::TarArchiveReader;
use crate::tar_archive::file_name::ArchiveFileName;
use crate::writer::segment_builder::GarbageCollectionGeneration;
use crate::writer::tar_writer::TarArchiveWriter;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn validate_archive_path_regular(path: &Path) -> Result<std::fs::Metadata> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(Error::InvalidFormat {
            details: format!("archive {} is not a regular file", path.display()),
        });
    }
    Ok(metadata)
}

pub(super) fn validate_archive_file_names_regular(
    directory: &Path,
    file_names: &[String],
) -> Result<()> {
    for file_name in file_names {
        validate_archive_path_regular(&directory.join(file_name))?;
    }
    Ok(())
}

fn validate_generation_paths_regular(
    directory: &Path,
    generations: &[ArchiveFileName],
) -> Result<()> {
    for generation in generations {
        validate_archive_path_regular(&directory.join(&generation.file_name))?;
    }
    Ok(())
}

fn open_regular_archive_candidate_no_follow(path: &Path) -> Result<Option<TarArchiveReader>> {
    let link_metadata = validate_archive_path_regular(path)?;
    if link_metadata.len() == 0 {
        return Ok(None);
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    let file_metadata = file.metadata()?;
    if !file_metadata.file_type().is_file() {
        return Err(Error::InvalidFormat {
            details: format!("archive {} is not a regular file", path.display()),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if link_metadata.dev() != file_metadata.dev() || link_metadata.ino() != file_metadata.ino()
        {
            return Err(Error::InvalidFormat {
                details: format!(
                    "archive {} changed file identity while opening",
                    path.display()
                ),
            });
        }
    }
    if file_metadata.len() == 0 {
        return Ok(None);
    }
    TarArchiveReader::open_file(path, &file).map(Some)
}

fn open_regular_archive_nonempty_no_follow(path: &Path) -> Result<TarArchiveReader> {
    open_regular_archive_candidate_no_follow(path)?.ok_or_else(|| Error::InvalidFormat {
        details: format!("archive {} is empty", path.display()),
    })
}

/// Picks the generation letter of one archive number to write against:
/// newest letter first, the first valid index wins. Also reports whether
/// any letter held bytes at all.
///
/// Zero-length letters are skipped exactly as the read path skips them
/// (`crate::store::open_archives_newest_valid_first`): a writer creates its
/// next archive lazily, and an empty file is that creation's race window —
/// or what it leaves behind when it is killed inside it. Opening one yields
/// no segments, so recovering the number would rebuild it as an archive
/// with no entries, which is not a file `TarArchiveWriter` ever creates.
pub(super) fn select_writable_generation(
    directory: &Path,
    generations: &[ArchiveFileName],
) -> (Option<TarArchiveReader>, bool) {
    if validate_generation_paths_regular(directory, generations).is_err() {
        return (None, true);
    }
    let mut any_nonempty = false;
    for candidate in generations.iter().rev() {
        let path = directory.join(&candidate.file_name);
        match open_regular_archive_candidate_no_follow(&path) {
            Ok(None) => {}
            Ok(Some(reader)) => {
                any_nonempty = true;
                if !reader.is_recovered() {
                    return (Some(reader), any_nonempty);
                }
            }
            Err(_) => {
                any_nonempty = true;
            }
        }
    }
    (None, any_nonempty)
}

/// Opens the winning generation letter of each archive number, deleting
/// the losers, and reports one completed archive number at a time.
pub(super) fn open_archive_numbers_for_writing(
    directory: &Path,
    by_number: std::collections::BTreeMap<u32, Vec<ArchiveFileName>>,
    observer: &mut dyn crate::progress::ProgressObserver,
) -> Result<Vec<TarArchiveReader>> {
    for generations in by_number.values() {
        validate_generation_paths_regular(directory, generations)?;
    }
    let archive_numbers = by_number.len();
    let mut archives = Vec::new();
    for (opened, (_, mut generations)) in by_number.into_iter().enumerate() {
        observer.step_advanced(crate::progress::count(opened));
        generations.sort_by_key(|name| name.file_generation);
        let (winner, any_nonempty) = select_writable_generation(directory, &generations);
        match winner {
            Some(reader) => {
                // Delete every other generation letter of this number.
                for stale in &generations {
                    if stale.file_name != reader.file_name() {
                        std::fs::remove_file(directory.join(&stale.file_name))?;
                    }
                }
                archives.push(reader);
            }
            // Every letter of this number is empty, so there is nothing to
            // recover and nothing to serve. Nothing is deleted here: the
            // number simply contributes no archive, which either frees it
            // for the next write to fill — the same thing the writer that
            // created it was about to do — or leaves the files for
            // cleanup's stale-archive task to remove under its own
            // plan-and-confirm contract. Reuse can only ever land on a
            // zero-byte file, because a single non-empty letter sends the
            // whole number down the recovery path instead.
            None if !any_nonempty => {}
            None => {
                archives.push(recover_archive_number(
                    directory,
                    &generations,
                    &mut VersionTwoAlreadyEstablished,
                )?);
            }
        }
    }
    observer.step_advanced(crate::progress::count(archive_numbers));
    Ok(archives)
}

/// The refusal an archive number earns when it holds bytes but no segment
/// the recovery scan can read. Naming the files matters more than usual
/// here: the operator has to decide whether to move them aside or keep them
/// as evidence, and neither the number nor an errno tells them which files
/// are involved.
///
/// The remedy deliberately does not name cleanup. `plan_stale_archives`
/// marks only *zero-byte* letters of an unindexed number stale; a non-empty
/// letter is preserved with a warning, precisely because it may still hold
/// unrecovered bytes. Telling the operator to run cleanup here would send
/// them to a command that will decline to act.
pub(super) fn unrecoverable_archive_number_refusal(generations: &[ArchiveFileName]) -> Error {
    let names: Vec<&str> = generations
        .iter()
        .map(|generation| generation.file_name.as_str())
        .collect();
    Error::InvalidFormat {
        details: format!(
            "archive number {} has no valid index and no recoverable segment in {}; \
             refusing to replace it with an empty archive. Cleanup preserves this file \
             rather than removing it, so opening the store for writing needs it moved \
             aside — keep it, it is the only copy of whatever it holds",
            generations.first().map_or(0, |first| first.archive_number),
            names.join(", ")
        ),
    }
}

/// Recovers one archive number with no valid index: scans every letter in
/// ascending order (later letters overwrite duplicates), rebuilds the
/// recovered segments as a fresh archive, and only after that archive is
/// written, fsynced, and re-validated are the originals retired to
/// `.bak` names and the replacement installed under the lowest letter's
/// file name. A failure before installation leaves every original in
/// place; a failure during installation rolls back best-effort (see
/// [`install_recovered_archive`]).
/// Gives a rebuilt archive the ownership and mode of the archive it replaces,
/// rather than the process umask.
///
/// Every other replacement path in maintenance does this; without it a store
/// whose archives are group-owned and setgid silently loses both on the one
/// file that was rewritten, and a later cleanup's apply-identity preflight
/// reads the wrong metadata. A target that does not exist yet has nothing to
/// inherit, which is not an error.
pub(super) fn inherit_replaced_archive_metadata(
    directory: &Path,
    target_name: &str,
    temporary_path: &Path,
) -> Result<()> {
    let Ok(source_metadata) = std::fs::symlink_metadata(directory.join(target_name)) else {
        return Ok(());
    };
    if !source_metadata.file_type().is_file() {
        return Ok(());
    }
    let staged = open_regular_file_no_follow(temporary_path, FileAccess::ReadWrite)?;
    preserve_file_metadata(&staged, &source_metadata)
}

/// Charges the caller's version-2 price at the last instant before a rebuilt
/// archive becomes visible.
///
/// The staged rebuild already exists, is durable, and has re-opened with a
/// valid index; nothing version-2 is visible yet. If authorization fails the
/// staging file is removed like every other pre-install failure, so the
/// number is left exactly as it was found.
pub(super) fn authorize_before_install(
    authorize: &mut dyn AuthorizeVersionTwoWrite,
    temporary_path: &Path,
) -> Result<()> {
    if let Err(error) = authorize.authorize() {
        let _ = std::fs::remove_file(temporary_path);
        return Err(error);
    }
    Ok(())
}

pub(super) fn recover_archive_number(
    directory: &Path,
    generations: &[ArchiveFileName],
    authorize: &mut dyn AuthorizeVersionTwoWrite,
) -> Result<TarArchiveReader> {
    let recovered = scan_recoverable_segments(directory, generations)?;
    // A non-empty file that yields no segment is residue this function
    // cannot act on: writing the replacement would produce an archive with
    // no entries, which `TarArchiveWriter` never creates at all, and the
    // re-open below would then fail on a missing path with a bare errno.
    // Refuse with the file names instead, and say what clears them.
    if recovered.is_empty() {
        return Err(unrecoverable_archive_number_refusal(generations));
    }

    // Parse every segment once — data *and* bulk, so blob identifier
    // strings whose block lists spill into bulk segments resolve too.
    // The parsed structures also back the provider that resolves blob
    // identifier strings across the recovered segments of this archive
    // number.
    let mut parsed_segments: HashMap<SegmentIdentifier, Arc<ParsedSegment>> = HashMap::new();
    for (identifier, bytes) in &recovered {
        parsed_segments.insert(
            *identifier,
            Arc::new(ParsedSegment::parse(*identifier, bytes)?),
        );
    }
    let provider = ArchiveSegmentsProvider {
        segments: recovered
            .iter()
            .filter_map(|(identifier, bytes)| {
                parsed_segments
                    .get(identifier)
                    .map(|parsed| (*identifier, (Arc::clone(parsed), bytes.as_slice())))
            })
            .collect(),
    };

    // Build the replacement beside the originals; nothing is renamed or
    // deleted until it exists, is durable, and re-opens with a valid
    // index.
    let target_name = &install_target_generation(directory, generations).file_name;
    let temporary_name = format!("{target_name}.recovering");
    let temporary_path = directory.join(&temporary_name);
    ensure_recovery_staging_absent(&temporary_path, &temporary_name)?;
    write_recovery_replacement(
        directory,
        target_name,
        &temporary_name,
        &temporary_path,
        &recovered,
        &parsed_segments,
        &provider,
    )?;
    if let Err(error) = inherit_replaced_archive_metadata(directory, target_name, &temporary_path) {
        let _ = std::fs::remove_file(&temporary_path);
        return Err(error);
    }
    crate::writer::compaction::fsync_directory(directory);
    match open_regular_archive_nonempty_no_follow(&temporary_path) {
        Ok(validated) if !validated.is_recovered() => drop(validated),
        Ok(_) => {
            let _ = std::fs::remove_file(&temporary_path);
            return Err(Error::InvalidFormat {
                details: format!("the rebuilt archive {temporary_name} failed index validation"),
            });
        }
        Err(error) => {
            let _ = std::fs::remove_file(&temporary_path);
            return Err(error);
        }
    }
    authorize_before_install(authorize, &temporary_path)?;
    install_recovered_archive(directory, generations, target_name, &temporary_path)
}

fn ensure_recovery_staging_absent(temporary_path: &Path, temporary_name: &str) -> Result<()> {
    match std::fs::symlink_metadata(temporary_path) {
        Ok(_) => Err(Error::InvalidFormat {
            details: format!(
                "{temporary_name} already exists as the residue of an interrupted rebuild; \
                 refusing to overwrite it — move it aside to retry"
            ),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn write_recovery_replacement(
    directory: &Path,
    target_name: &str,
    temporary_name: &str,
    temporary_path: &Path,
    recovered: &[(SegmentIdentifier, Vec<u8>)],
    parsed_segments: &HashMap<SegmentIdentifier, Arc<ParsedSegment>>,
    provider: &ArchiveSegmentsProvider<'_>,
) -> Result<()> {
    let mut created_staging_file = false;
    let mut write_replacement = || -> Result<()> {
        let mut writer =
            TarArchiveWriter::new_exclusive_staged(directory, temporary_name, target_name);
        for (identifier, bytes) in recovered {
            let (generation, references, binary_references) =
                if let Some(parsed) = parsed_segments.get(identifier) {
                    // Fail closed when a blob identifier cannot be
                    // resolved: publishing an incomplete catalog would let
                    // AEM's blob garbage collection delete a
                    // still-referenced binary.
                    let segment = provider.segment(*identifier)?;
                    let binary_references =
                        read_blob_identifiers(provider, &segment).map_err(|error| {
                            Error::InvalidFormat {
                                details: format!(
                                    "cannot rebuild the binary references catalog while \
                                 recovering {target_name}: an external blob identifier in \
                                 segment {identifier} does not resolve within the recovered \
                                 segments ({error}); refusing to publish an incomplete \
                                 catalog, which could let blob garbage collection delete \
                                 referenced binaries"
                                ),
                            }
                        })?;
                    (
                        GarbageCollectionGeneration {
                            generation: parsed.generation,
                            full_generation: parsed.full_generation,
                            is_compacted: parsed.is_compacted,
                        },
                        parsed.referenced_segments.clone(),
                        binary_references,
                    )
                } else {
                    (
                        GarbageCollectionGeneration {
                            generation: 0,
                            full_generation: 0,
                            is_compacted: false,
                        },
                        Vec::new(),
                        Vec::new(),
                    )
                };
            let write_result = writer.write_segment(
                *identifier,
                bytes,
                generation,
                &references,
                &binary_references,
            );
            created_staging_file |= writer.created_file().is_some();
            write_result?;
        }
        writer.close()?;
        Ok(())
    };
    if let Err(error) = write_replacement() {
        if created_staging_file {
            let _ = std::fs::remove_file(temporary_path);
        }
        return Err(error);
    }
    Ok(())
}

/// Scans every generation letter of one archive number in ascending
/// order — later letters overwrite duplicate segments — returning the
/// recovered segments in scan order.
/// Whether a rebuild of this archive number would find anything to rebuild
/// from — the same question [`scan_recoverable_segments`] answers, without
/// materializing an answer nobody wants.
///
/// The scan copies every segment's bytes into owned buffers, so asking it
/// this question allocates the whole archive to discard it, and does so in
/// the survey that now runs before every repair. `segment_count()` on a
/// recovery-scanned reader is the length of that same scan's entry list,
/// read straight off the memory map. It is also exactly what the cleanup
/// side reads off its already-open readers, so both callers now derive the
/// predicate the same way and cannot drift apart.
pub(super) fn any_recoverable_segment(directory: &Path, generations: &[ArchiveFileName]) -> bool {
    if validate_generation_paths_regular(directory, generations).is_err() {
        return false;
    }
    generations.iter().any(|generation| {
        open_regular_archive_candidate_no_follow(&directory.join(&generation.file_name))
            .ok()
            .flatten()
            .is_some_and(|reader| reader.segment_count() > 0)
    })
}

pub(super) fn scan_recoverable_segments(
    directory: &Path,
    generations: &[ArchiveFileName],
) -> Result<Vec<(SegmentIdentifier, Vec<u8>)>> {
    validate_generation_paths_regular(directory, generations)?;
    let mut recovered: Vec<(SegmentIdentifier, Vec<u8>)> = Vec::new();
    let mut positions: HashMap<SegmentIdentifier, usize> = HashMap::new();
    for generation in generations {
        let path = directory.join(&generation.file_name);
        if let Some(reader) = open_regular_archive_candidate_no_follow(&path)? {
            for identifier in reader.segment_identifiers() {
                if let Some(bytes) = reader.segment_data(identifier) {
                    if let Some(&position) = positions.get(&identifier) {
                        recovered[position].1 = bytes.to_vec();
                    } else {
                        positions.insert(identifier, recovered.len());
                        recovered.push((identifier, bytes.to_vec()));
                    }
                }
            }
        }
    }
    Ok(recovered)
}

/// Retires the original generation letters to `.bak` names and installs
/// the validated replacement under the target name. The target's own
/// original is preserved through a hard link (or, on filesystems without
/// hard links, a full copy), so a `.tar` under the target name exists at
/// every instant; the other letters are plain renames. An *error* at any
/// step — including the final re-open — rolls every completed step back,
/// normally leaving the originals under their own names. The rollback is
/// best effort: a rollback rename that itself fails cannot be recovered
/// further, is dropped in favor of reporting the primary error, and can
/// leave a mix of `.bak` and installed states — as can a *crash*
/// mid-installation, the inherent limit of multi-file replacement. The
/// `.bak` copies always preserve the original bytes for manual repair.
pub(super) fn install_recovered_archive(
    directory: &Path,
    generations: &[ArchiveFileName],
    target_name: &str,
    temporary_path: &Path,
) -> Result<TarArchiveReader> {
    validate_generation_paths_regular(directory, generations)?;
    validate_archive_path_regular(temporary_path)?;
    let mut renamed: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut target_backup: Option<PathBuf> = None;
    let roll_back = |renamed: &[(PathBuf, PathBuf)]| {
        for (original, backup) in renamed.iter().rev() {
            let _ = std::fs::rename(backup, original);
        }
    };
    for generation in generations {
        let path = directory.join(&generation.file_name);
        // Zero-length letters hold nothing to preserve and are not archives;
        // retiring one would only manufacture an empty `.bak`. They stay for
        // the stale-archive task, which plans and confirms their removal.
        let link_metadata = match validate_archive_path_regular(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                if let Some(backup) = &target_backup {
                    let _ = std::fs::remove_file(backup);
                }
                roll_back(&renamed);
                return Err(error);
            }
        };
        if link_metadata.len() == 0 {
            continue;
        }
        let backup = backup_path(directory, &generation.file_name);
        if generation.file_name == *target_name {
            // The target keeps its directory entry: the backup is a
            // second link (or a copy) of the same content, never a
            // rename away.
            if std::fs::hard_link(&path, &backup).is_err()
                && let Err(error) = copy_backup_synced(&path, &backup)
            {
                roll_back(&renamed);
                return Err(error.into());
            }
            target_backup = Some(backup);
        } else if let Err(error) = std::fs::rename(&path, &backup) {
            roll_back(&renamed);
            return Err(error.into());
        } else {
            renamed.push((path, backup));
        }
    }
    let target_path = directory.join(target_name);
    if let Err(error) = std::fs::rename(temporary_path, &target_path) {
        if let Some(backup) = &target_backup {
            let _ = std::fs::remove_file(backup);
        }
        roll_back(&renamed);
        return Err(error.into());
    }
    crate::writer::compaction::fsync_directory(directory);
    match open_regular_archive_nonempty_no_follow(&target_path) {
        Ok(reader) => Ok(reader),
        Err(error) => {
            // The replacement was validated before installation, so a
            // failing re-open is environmental (for example an I/O
            // error). Restore the original atomically from its backup
            // link and undo the other renames before reporting.
            if let Some(backup) = &target_backup {
                let _ = std::fs::rename(backup, &target_path);
            }
            roll_back(&renamed);
            crate::writer::compaction::fsync_directory(directory);
            Err(error)
        }
    }
}

/// Copies `source` into a newly created `backup` without following symlinks,
/// then fsyncs the copy before the caller installs the replacement archive.
fn copy_backup_synced(source: &Path, backup: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut destination = options.open(backup)?;
    let mut copy_and_sync = || -> std::io::Result<()> {
        let mut source_options = std::fs::OpenOptions::new();
        source_options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            source_options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut source_file = source_options.open(source)?;
        std::io::copy(&mut source_file, &mut destination)?;
        destination.sync_all()?;
        Ok(())
    };
    if let Err(error) = copy_and_sync() {
        drop(destination);
        let _ = std::fs::remove_file(backup);
        return Err(error);
    }
    Ok(())
}

/// The first free `.bak` name for a damaged archive: `name.bak`, then
/// `name.2.bak`, `name.3.bak`, … Uses `symlink_metadata` so dangling
/// symlinks are treated as occupied rather than free.
pub(super) fn backup_path(directory: &Path, file_name: &str) -> PathBuf {
    let first = directory.join(format!("{file_name}.bak"));
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let mut counter = 2u32;
    loop {
        let candidate = directory.join(format!("{file_name}.{counter}.bak"));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        counter += 1;
    }
}

#[cfg(test)]
mod tests {
    use crate::content::provider::SegmentProvider;
    use crate::store::Repository;

    use crate::writer::store_writer::repository::*;

    use crate::writer::store_writer::test_support::*;

    /// An empty archive file is what a writer killed inside its own lazy
    /// next-archive creation leaves behind — the read path has always
    /// skipped it. Before this was mirrored here, the number fell to
    /// `recover_archive_number`, which rebuilt it as an archive with no
    /// entries; `TarArchiveWriter` never creates a file for that, so the
    /// re-open failed on a missing path and every froe write command
    /// reported a bare `No such file or directory`.
    #[test]
    fn an_empty_archive_file_does_not_break_opening_for_writing() {
        let directory = TestDirectory::new("empty-archive-open");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let empty = directory.path.join("data00009a.tar");
        std::fs::write(&empty, b"").expect("create the empty archive");

        let store = WritableRepository::open(&directory.path).expect("write open must succeed");
        let head = store.head();
        assert!(store.segment(head.segment).is_ok(), "head still resolves");
        store.close().expect("close");

        Repository::open(&directory.path).expect("the reader still opens");
    }
    /// A non-empty letter that yields no recoverable segment is residue
    /// `recover_archive_number` cannot act on. It must say so, not surface
    /// the `ENOENT` of the replacement it declined to write.
    #[test]
    fn an_unrecoverable_archive_is_refused_with_its_file_name() {
        let directory = TestDirectory::new("unrecoverable-archive");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        // 512-byte blocks that are neither a valid index nor a parseable
        // tar entry: the scan recovers nothing from them.
        let junk = directory.path.join("data00009a.tar");
        std::fs::write(&junk, vec![0x5au8; 4096]).expect("write junk archive");

        let message = match WritableRepository::open(&directory.path) {
            Ok(_) => panic!("opening for writing must refuse an unrecoverable archive"),
            Err(error) => error.to_string(),
        };
        assert!(
            message.contains("data00009a.tar"),
            "the refusal names the unusable file: {message}"
        );
        assert!(
            message.contains("no recoverable segment"),
            "the refusal states why: {message}"
        );
        assert!(
            !message.contains("No such file or directory"),
            "the refusal must not surface a bare errno: {message}"
        );
        assert!(junk.exists(), "the refusal leaves the file in place");
    }

    #[test]
    fn archives_without_an_index_are_recovered_with_backups() {
        let directory = TestDirectory::new("write-recovery");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        // Truncate the archive's trailers, leaving only entry data.
        let path = directory.path.join("data00000a.tar");
        let full = std::fs::read(&path).expect("read");
        // Find the first trailer: the '.brf' entry header.
        let trailer_start = full
            .windows(4)
            .position(|window| window == b".brf")
            .map(|position| (position / 512) * 512)
            .expect("brf trailer present");
        let mut truncated = full[..trailer_start].to_vec();
        truncated.extend_from_slice(&[0u8; 1024]);
        std::fs::write(&path, &truncated).expect("truncate");

        {
            let store = WritableRepository::open(&directory.path).expect("recovering open");
            let head = store.head();
            assert!(
                store.segment(head.segment).is_ok(),
                "head segment recovered"
            );
            store.close().expect("close");
        }
        assert!(
            directory.path.join("data00000a.tar.bak").exists(),
            "the damaged archive is backed up"
        );
        let repository = Repository::open(&directory.path).expect("reader opens");
        assert!(
            !repository
                .archives()
                .iter()
                .any(crate::tar_archive::archive::TarArchiveReader::is_recovered),
            "the regenerated archive has a valid index"
        );
        repository.content_root().expect("content root resolves");
    }

    fn truncate_archive_trailers(path: &std::path::Path) {
        let full = std::fs::read(path).expect("read archive");
        let trailer_start = full
            .windows(4)
            .position(|window| window == b".brf")
            .map(|position| (position / 512) * 512)
            .expect("brf trailer present");
        let mut truncated = full[..trailer_start].to_vec();
        truncated.extend_from_slice(&[0u8; 1024]);
        std::fs::write(path, &truncated).expect("truncate archive");
    }

    #[test]
    fn existing_recovering_residue_refuses_open_without_deleting_it() {
        let directory = TestDirectory::new("preserve-recovering-residue");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        truncate_archive_trailers(&directory.path.join("data00000a.tar"));

        let residue_path = directory.path.join("data00000a.tar.recovering");
        let sentinel = b"interrupted rebuild residue";
        std::fs::write(&residue_path, sentinel).expect("write recovering residue");

        let Err(error) = WritableRepository::open(&directory.path) else {
            panic!("existing .recovering residue must refuse WritableRepository::open");
        };
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat refusal, got {error:?}"
        );
        assert!(
            error.to_string().contains("data00000a.tar.recovering"),
            "refusal should name the existing residue: {error}"
        );
        assert_eq!(
            std::fs::read(&residue_path).expect("residue still present"),
            sentinel,
            "the pre-existing .recovering residue must not be deleted or overwritten"
        );
    }

    #[test]
    fn recovered_archive_writes_canonical_trailer_entry_names() {
        let directory = TestDirectory::new("recovery-canonical-trailers");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let archive_path = directory.path.join("data00000a.tar");
        truncate_archive_trailers(&archive_path);

        {
            let store = WritableRepository::open(&directory.path).expect("recovering open");
            store.close().expect("close");
        }

        let bytes = std::fs::read(&archive_path).expect("read recovered archive");
        let mut offset = 0usize;
        let mut entry_names = Vec::new();
        while let Some(header) = crate::tar_archive::entry_header::TarEntryHeader::parse(
            bytes.get(offset..).unwrap_or_default(),
        ) {
            entry_names.push(header.name.clone());
            offset += header.occupied_bytes() as usize;
        }
        assert!(
            entry_names.iter().any(|name| name == "data00000a.tar.brf"),
            "expected data00000a.tar.brf in {entry_names:?}"
        );
        assert!(
            entry_names.iter().any(|name| name == "data00000a.tar.gph"),
            "expected data00000a.tar.gph in {entry_names:?}"
        );
        assert!(
            entry_names.iter().any(|name| name == "data00000a.tar.idx"),
            "expected data00000a.tar.idx in {entry_names:?}"
        );
        assert!(
            !entry_names.iter().any(|name| name.contains(".recovering")),
            "recovered archive must not embed .recovering trailer names: {entry_names:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn recovery_never_follows_or_overwrites_dangling_backup_symlink() {
        let directory = TestDirectory::new("recovery-dangling-bak-symlink");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        truncate_archive_trailers(&directory.path.join("data00000a.tar"));

        let victim_target = directory.path.join("outside-target.txt");
        let symlink_bak = directory.path.join("data00000a.tar.bak");
        std::os::unix::fs::symlink(&victim_target, &symlink_bak).expect("create dangling symlink");

        let store = WritableRepository::open(&directory.path).expect("recovering open");
        store.close().expect("close");

        assert!(
            !victim_target.exists(),
            "dangling backup symlink target must never be created or written"
        );
        assert!(
            std::fs::symlink_metadata(&symlink_bak)
                .expect("symlink metadata")
                .file_type()
                .is_symlink(),
            "existing dangling symlink at data00000a.tar.bak must remain untouched"
        );
        assert!(
            directory.path.join("data00000a.tar.2.bak").exists(),
            "recovery must select the next free .bak name"
        );
    }

    #[cfg(unix)]
    #[test]
    fn copy_backup_synced_refuses_dangling_symlink_destination() {
        let directory = TestDirectory::new("copy-backup-dangling-symlink");
        let source = directory.path.join("source.tar");
        std::fs::write(&source, b"archive-bytes").expect("write source");

        let victim_target = directory.path.join("victim.txt");
        let dangling = directory.path.join("data00000a.tar.bak");
        std::os::unix::fs::symlink(&victim_target, &dangling).expect("create dangling symlink");

        let error = super::copy_backup_synced(&source, &dangling)
            .expect_err("copy_backup_synced must reject a dangling symlink target");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(
            !victim_target.exists(),
            "dangling symlink target must not be created"
        );
    }

    #[cfg(unix)]
    #[test]
    fn inherit_replaced_archive_metadata_ignores_symlinked_source() {
        use std::os::unix::fs::PermissionsExt;

        let directory = TestDirectory::new("inherit-metadata-symlink-source");
        let outside_source = directory.path.join("outside-source.tar");
        std::fs::write(&outside_source, b"source").expect("write outside source");
        std::fs::set_permissions(&outside_source, std::fs::Permissions::from_mode(0o640))
            .expect("set outside source permissions");

        let source_link = directory.path.join("data00000a.tar");
        std::os::unix::fs::symlink(&outside_source, &source_link).expect("symlink source");

        let temporary = directory.path.join("data00000a.tar.recovering");
        std::fs::write(&temporary, b"staged").expect("write temporary");
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))
            .expect("set temporary permissions");

        super::inherit_replaced_archive_metadata(&directory.path, "data00000a.tar", &temporary)
            .expect("symlinked source should be ignored");

        let temporary_mode = std::fs::symlink_metadata(&temporary)
            .expect("temporary metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            temporary_mode, 0o600,
            "temporary must not inherit permissions from a symlinked source"
        );
    }

    #[cfg(unix)]
    #[test]
    fn inherit_replaced_archive_metadata_refuses_symlinked_temporary() {
        use std::os::unix::fs::PermissionsExt;

        let directory = TestDirectory::new("inherit-metadata-symlink-temp");
        let source = directory.path.join("data00000a.tar");
        std::fs::write(&source, b"source").expect("write source");
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o640))
            .expect("set source permissions");

        let victim = directory.path.join("victim.tar");
        std::fs::write(&victim, b"victim").expect("write victim");
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o600))
            .expect("set victim permissions");

        let temporary_link = directory.path.join("data00000a.tar.recovering");
        std::os::unix::fs::symlink(&victim, &temporary_link).expect("symlink temporary");

        super::inherit_replaced_archive_metadata(
            &directory.path,
            "data00000a.tar",
            &temporary_link,
        )
        .expect_err("inherit_replaced_archive_metadata must refuse symlinked temporary");

        let victim_mode = std::fs::symlink_metadata(&victim)
            .expect("victim metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            victim_mode, 0o600,
            "symlinked temporary target permissions must remain untouched"
        );
    }
}
