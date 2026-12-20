//! New binaries in a Jackrabbit `FileDataStore` directory, as Oak's
//! `DataStoreBlobStore` over an `OakFileDataStore` stores them
//! (`docs/analysis/write-registration-and-blobs.md` §6).
//!
//! * **Where a binary goes** (§6.1, §6.3, §6.5). Below 16 512 bytes
//!   (`Segment.MEDIUM_LIMIT`, the segment writer's inline threshold) it
//!   stays a segment value record. From 16 512 bytes up to the minimum
//!   record length it becomes an in-memory record: the id `0x` followed by
//!   two lower-case hex digits per byte, and no file. Above the minimum
//!   record length it becomes a data-store record. The segment stores the
//!   id as an external blob id record, which also enters the archive's
//!   binary-references index.
//! * **The id** (§6.3, §6.4): the lower-case hex SHA-256 of the content,
//!   followed by `#` and the decimal length unless the length is left out
//!   of ids (`encodeLengthInId`).
//! * **The record** (§6.4): streamed into a temporary file `tmp…tmp` in the
//!   data store root while it is hashed, then placed at
//!   `root/id[0..2]/id[2..4]/id[4..6]/id`. A record already there is never
//!   rewritten: its length is checked (a mismatch is Oak's "SHA-256
//!   collision") and its modification time advanced as Oak's
//!   `FileDataStore.addRecord` does, so data store garbage collection sees
//!   it in use.
//! * **Durability** (§6.5, §10.4) is froe's addition: the temporary file is
//!   fsynced, published with a hard link — atomic, and unlike a rename it
//!   can never replace an existing record — and every directory on its
//!   path is fsynced, all before the segment naming the record is written,
//!   so a published head never names a missing record. A failed or
//!   interrupted batch can leave records nothing references; Oak's data
//!   store garbage collection removes them, and a retry finds them in
//!   place.
//! * **Untrusted directories**: the named root is resolved once; below it,
//!   a symbolic link at a record directory or record path is refused, so
//!   nothing is written outside the root.
//!
//! The dry run, and the plan made under the lock, only hash: they compute
//! every id without writing a byte.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::{Error, Result};
use crate::sha256::{Sha256, lower_hex};
use crate::tar_archive::TarArchiveReader;
use crate::writer::content_edit::problem::{EditError, EditResult};

/// `OakFileDataStore.DEFAULT_MIN_RECORD_LENGTH` (§6.3).
pub const DEFAULT_MIN_RECORD_LENGTH: u32 = 4096;

/// The largest minimum record length froe accepts: Java's
/// `getMinRecordLength() + 1` must still be an `int`.
const MAXIMUM_MIN_RECORD_LENGTH: u32 = i32::MAX as u32 - 1;

/// How far `FileDataStore.addRecord` advances an existing record's
/// modification time (`ACCESS_TIME_RESOLUTION`, 2 seconds).
const ACCESS_TIME_RESOLUTION: Duration = Duration::from_secs(2);

/// How many of the store's existing record ids are looked up in the named
/// directory to recognize it as the store's data store.
const SAMPLED_IDENTIFIERS: usize = 64;

/// The read size when streaming a record.
const CHUNK: usize = 64 * 1024;

/// The `FileDataStore` new binaries go to: `--data-store`,
/// `--data-store-min-record-length` and `--data-store-length-in-id`
/// (§6.8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataStoreOptions {
    /// The data store root (the `FileDataStore` `path`).
    pub directory: PathBuf,
    /// Content up to this length is kept in an in-memory `0x` id rather
    /// than a record ([`DEFAULT_MIN_RECORD_LENGTH`] unless configured).
    pub min_record_length: u32,
    /// Whether ids end in `#` and the length (`encodeLengthInId`, default
    /// `true`).
    pub length_in_id: bool,
}

impl DataStoreOptions {
    /// Oak's defaults for the data store at `directory`.
    #[must_use]
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        DataStoreOptions {
            directory: directory.into(),
            min_record_length: DEFAULT_MIN_RECORD_LENGTH,
            length_in_id: true,
        }
    }
}

/// A data store checked against the segment store it serves.
#[derive(Clone, Debug)]
pub(crate) struct DataStore {
    root: PathBuf,
    min_record_length: u64,
    length_in_id: bool,
    writes: bool,
    /// Where a store that only hashes keeps the records it would have
    /// written, so the same run can read them back — the index cycle of a
    /// trial or a dry run extracts a new binary's text and reads a new
    /// analyzer resource. Outside the data store, and removed with the
    /// last clone.
    shadow: Option<std::sync::Arc<Shadow>>,
}

/// A private scratch directory of records a hashing store computed.
#[derive(Debug)]
struct Shadow {
    root: std::sync::Mutex<Option<PathBuf>>,
    /// A trial may read records the batch staged before its starting head.
    /// It creates all of its own records under the trial's private root.
    parent: Option<std::sync::Arc<Shadow>>,
}

impl Shadow {
    fn new(parent: Option<std::sync::Arc<Self>>) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Shadow {
            root: std::sync::Mutex::new(None),
            parent,
        })
    }

    fn root_dir(&self) -> Option<PathBuf> {
        self.root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The shadow copy of record `name`, once the directory exists.
    fn record(&self, name: &str) -> Option<PathBuf> {
        self.root_dir().map(|root| root.join(name))
    }

    fn ensure_root(&self) -> Result<PathBuf> {
        const MAX_ATTEMPTS: usize = 32;
        let mut guard = self
            .root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(root) = guard.as_ref() {
            return Ok(root.clone());
        }
        let base = std::env::temp_dir();
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        for attempt in 1..=MAX_ATTEMPTS {
            let candidate = base.join(format!(
                "froe-data-store-shadow-{}-{:08x}{:08x}",
                std::process::id(),
                crate::writer::identifier_generator::random_u32(),
                crate::writer::identifier_generator::random_u32()
            ));
            match builder.create(&candidate) {
                Ok(()) => {
                    *guard = Some(candidate.clone());
                    return Ok(candidate);
                }
                Err(error)
                    if error.kind() == ErrorKind::AlreadyExists && attempt < MAX_ATTEMPTS => {}
                Err(error) => return Err(with_path(&candidate, &error)),
            }
        }
        Err(Error::InputOutput(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "failed to create a unique data-store shadow directory",
        )))
    }

    /// Opens the shadow copy of a record being hashed.
    fn create(&self) -> Result<(PathBuf, File)> {
        const MAX_ATTEMPTS: usize = 16;
        let root = self.ensure_root()?;
        for attempt in 1..=MAX_ATTEMPTS {
            let path = root.join(format!(
                "tmp{}{}.tmp",
                crate::writer::identifier_generator::random_u32(),
                crate::writer::identifier_generator::random_u32()
            ));
            match File::options().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(error)
                    if error.kind() == ErrorKind::AlreadyExists && attempt < MAX_ATTEMPTS => {}
                Err(error) => return Err(with_path(&path, &error)),
            }
        }
        Err(Error::InputOutput(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "failed to create a unique shadow temporary file",
        )))
    }
}

impl Drop for Shadow {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.root.lock()
            && let Some(root) = guard.take()
        {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

/// The rule every data-store refusal is reported under.
const RULE: &str = "R-external-blob-store";

impl DataStore {
    pub(in crate::writer::content_edit) fn directory(&self) -> &Path {
        &self.root
    }

    /// Resolves `options` for a store whose archives are `archives`, for
    /// hashing only: the root is an existing directory, the id form agrees
    /// with the ids the store already holds, and, when the store holds
    /// data-store ids, the directory holds some of their records.
    pub(crate) fn open(
        options: &DataStoreOptions,
        archives: &[TarArchiveReader],
    ) -> EditResult<Self> {
        let named = options.directory.display().to_string();
        if options.min_record_length > MAXIMUM_MIN_RECORD_LENGTH {
            return Err(EditError::rule(
                RULE,
                "/",
                format!(
                    "the minimum record length {} is above Java's limit {MAXIMUM_MIN_RECORD_LENGTH}",
                    options.min_record_length
                ),
            ));
        }
        let root = std::fs::canonicalize(&options.directory).map_err(|error| {
            EditError::rule(RULE, "/", format!("--data-store {named}: {error}"))
        })?;
        if !root.is_dir() {
            return Err(EditError::rule(
                RULE,
                "/",
                format!("--data-store {named} is not a directory"),
            ));
        }
        let data_store = DataStore {
            root,
            min_record_length: u64::from(options.min_record_length),
            length_in_id: options.length_in_id,
            writes: false,
            shadow: Some(Shadow::new(None)),
        };
        data_store.check_existing(&existing_identifiers(archives), &named)?;
        Ok(data_store)
    }

    /// This data store, writing records rather than only hashing.
    pub(crate) fn writing(&self) -> Self {
        DataStore {
            writes: true,
            shadow: None,
            ..self.clone()
        }
    }

    /// This data store, only hashing: what a run whose records are
    /// discarded — automatic versioning's trial — uses.
    pub(crate) fn hashing(&self) -> Self {
        DataStore {
            writes: false,
            shadow: Some(Shadow::new(self.shadow.clone())),
            ..self.clone()
        }
    }

    /// The store's own ids against this configuration: some id must have
    /// the configured form (§6.8), and when the store names data-store
    /// records, the directory must hold some of them — otherwise it is not
    /// this store's `FileDataStore`, and a cloud data store (S3, Azure) is
    /// not writable offline (§6.6).
    fn check_existing(&self, identifiers: &[String], named: &str) -> EditResult<()> {
        if identifiers.is_empty() {
            return Ok(());
        }
        if !identifiers
            .iter()
            .any(|identifier| identifier.contains('#') == self.length_in_id)
        {
            let form = if self.length_in_id {
                "without the length"
            } else {
                "with the length"
            };
            return Err(EditError::rule(
                RULE,
                "/",
                format!(
                    "the store's blob ids are all written {form} (`#<length>`); set \
                     --data-store-length-in-id to match"
                ),
            ));
        }
        let records: Vec<&str> = identifiers
            .iter()
            .filter_map(|identifier| record_name(identifier))
            .take(SAMPLED_IDENTIFIERS)
            .collect();
        let inline_only = identifiers
            .iter()
            .all(|identifier| identifier.starts_with("0x"));
        if inline_only {
            return Ok(());
        }
        let found = records.iter().any(|name| {
            std::fs::symlink_metadata(record_path(&self.root, name))
                .is_ok_and(|metadata| metadata.is_file())
        });
        if found {
            return Ok(());
        }
        Err(EditError::rule(
            RULE,
            "/",
            format!(
                "--data-store {named} holds none of the records the store references, so it is \
                 not this store's FileDataStore; a cloud data store (S3, Azure) cannot be \
                 written offline, as Oak itself cannot open it without the service"
            ),
        ))
    }

    /// The external id for a binary of at least 16 512 bytes whose first
    /// bytes are `prefix` — at most `min_record_length + 1` of them, fewer
    /// only when the stream ended — and whose remainder is `rest`. Writes
    /// and fsyncs the record when this data store writes.
    pub(crate) fn identifier(&self, prefix: &[u8], rest: &mut dyn Read) -> Result<String> {
        let (name, length) = if prefix.len() as u64 <= self.min_record_length {
            (format!("0x{}", lower_hex(prefix)), prefix.len() as u64)
        } else if self.writes {
            self.add_record(prefix, rest)?
        } else {
            self.hash_record(prefix, rest)?
        };
        Ok(if self.length_in_id {
            format!("{name}#{length}")
        } else {
            name
        })
    }

    /// A record's name and length without writing it to the data store;
    /// its bytes go to the shadow, when there is one.
    fn hash_record(&self, prefix: &[u8], rest: &mut dyn Read) -> Result<(String, u64)> {
        let mut sha = Sha256::new();
        sha.update(prefix);
        let Some(shadow) = &self.shadow else {
            let length = prefix.len() as u64
                + stream(rest, |chunk| {
                    sha.update(chunk);
                    Ok(())
                })?;
            return Ok((lower_hex(&sha.finish()), length));
        };
        let (temporary, mut file) = shadow.create()?;
        file.write_all(prefix)?;
        let length = prefix.len() as u64
            + stream(rest, |chunk| {
                sha.update(chunk);
                file.write_all(chunk)
            })?;
        drop(file);
        let name = lower_hex(&sha.finish());
        let destination = shadow.record(&name).ok_or_else(|| {
            Error::InputOutput(std::io::Error::new(
                ErrorKind::NotFound,
                "data-store shadow directory missing after create",
            ))
        })?;
        std::fs::rename(&temporary, destination).map_err(|error| with_path(&temporary, &error))?;
        Ok((name, length))
    }

    /// The prefix [`Self::identifier`] needs.
    pub(crate) fn prefix_length(&self) -> u64 {
        self.min_record_length + 1
    }

    /// `FileDataStore.addRecord` (§6.4), made durable: the record's name
    /// and length.
    fn add_record(&self, prefix: &[u8], rest: &mut dyn Read) -> Result<(String, u64)> {
        let (temporary, mut file) = self.create_temporary()?;
        let added = (|| {
            let mut sha = Sha256::new();
            sha.update(prefix);
            file.write_all(prefix)?;
            let length = prefix.len() as u64
                + stream(rest, |chunk| {
                    sha.update(chunk);
                    file.write_all(chunk)
                })?;
            file.sync_all()?;
            drop(file);
            let name = lower_hex(&sha.finish());
            self.place(&temporary, &name, length)?;
            Ok((name, length))
        })();
        match std::fs::remove_file(&temporary) {
            Err(error) if error.kind() != ErrorKind::NotFound && added.is_ok() => Err(error.into()),
            _ => added,
        }
    }

    /// A new `tmp<random>.tmp` in the root, as `File.createTempFile`.
    fn create_temporary(&self) -> Result<(PathBuf, File)> {
        let mut attempts = 0;
        loop {
            let path = self.root.join(format!(
                "tmp{}{}.tmp",
                crate::writer::identifier_generator::random_u32(),
                crate::writer::identifier_generator::random_u32()
            ));
            match File::options().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists && attempts < 16 => {
                    attempts += 1;
                }
                Err(error) => return Err(with_path(&path, &error)),
            }
        }
    }

    /// Publishes the fsynced `temporary` as the record `name` of `length`
    /// bytes, or confirms the record already there.
    fn place(&self, temporary: &Path, name: &str, length: u64) -> Result<()> {
        const MAX_PLACE_ATTEMPTS: usize = 8;
        let mut directories = vec![self.root.clone()];
        for level in 0..3 {
            let directory = directories[level].join(&name[level * 2..level * 2 + 2]);
            ensure_directory(&directory)?;
            directories.push(directory);
        }
        let target = directories[3].join(name);
        let mut placed = existing_record(&target, length)?;
        for _ in 0..MAX_PLACE_ATTEMPTS {
            if placed {
                break;
            }
            match std::fs::hard_link(temporary, &target) {
                Ok(()) => {
                    placed = true;
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    placed = existing_record(&target, length)?;
                }
                Err(error) if error.kind() == ErrorKind::Unsupported => {
                    std::fs::rename(temporary, &target)
                        .map_err(|error| with_path(&target, &error))?;
                    placed = true;
                }
                Err(error) => return Err(with_path(&target, &error)),
            }
        }
        if !placed {
            return Err(with_path(
                &target,
                &std::io::Error::new(
                    ErrorKind::AlreadyExists,
                    "data-store record disappeared repeatedly during publication",
                ),
            ));
        }
        for directory in directories.iter().rev() {
            File::open(directory)
                .and_then(|handle| handle.sync_all())
                .map_err(|error| with_path(directory, &error))?;
        }
        Ok(())
    }
}

/// Reads `reader` to its end in chunks, handing each to `consume`; the
/// number of bytes read.
fn stream(
    reader: &mut dyn Read,
    mut consume: impl FnMut(&[u8]) -> std::io::Result<()>,
) -> Result<u64> {
    let mut chunk = vec![0u8; CHUNK];
    let mut length = 0u64;
    loop {
        let read = match reader.read(&mut chunk) {
            Ok(0) => return Ok(length),
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        consume(&chunk[..read])?;
        length += read as u64;
    }
}

/// Whether a record is already at `target`: a regular file of `length`
/// bytes, its modification time advanced as `FileDataStore.addRecord`
/// does. A file of another length is Oak's "SHA-256 collision"; a link or
/// anything else is refused.
fn existing_record(target: &Path, length: u64) -> Result<bool> {
    let metadata = match std::fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(with_path(target, &error)),
    };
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
    let touched = SystemTime::now() + ACCESS_TIME_RESOLUTION;
    if metadata.modified().is_ok_and(|modified| modified < touched) {
        // A record froe cannot touch is one garbage collection cannot
        // delete either (`FileDataStore.setLastModified`).
        match open_nofollow(target) {
            Ok(file) => {
                let opened = file.metadata().map_err(|error| with_path(target, &error))?;
                if !opened.file_type().is_file() {
                    return Err(Error::InvalidFormat {
                        details: format!(
                            "{} is not a regular file; froe follows no link outside the data store",
                            target.display()
                        ),
                    });
                }
                match file.set_modified(touched) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::PermissionDenied => {}
                    Err(error) => return Err(with_path(target, &error)),
                }
            }
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {}
            Err(error) => return Err(with_path(target, &error)),
        }
    }
    Ok(true)
}

/// Makes `directory` exist as a real directory, refusing a link.
fn ensure_directory(directory: &Path) -> Result<()> {
    match std::fs::create_dir(directory) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(with_path(directory, &error)),
    }
    let metadata =
        std::fs::symlink_metadata(directory).map_err(|error| with_path(directory, &error))?;
    if metadata.file_type().is_dir() {
        Ok(())
    } else {
        Err(Error::InvalidFormat {
            details: format!(
                "{} is not a directory; froe follows no link out of the data store",
                directory.display()
            ),
        })
    }
}

fn with_path(path: &Path, error: &std::io::Error) -> Error {
    Error::InputOutput(std::io::Error::new(
        error.kind(),
        format!("{}: {error}", path.display()),
    ))
}

/// Every blob id the store's binary-references indexes hold.
fn existing_identifiers(archives: &[TarArchiveReader]) -> Vec<String> {
    let mut identifiers = Vec::new();
    for archive in archives {
        let Some(references) = archive.binary_references() else {
            continue;
        };
        for generation in references.generations {
            for (_, segment) in generation.segments {
                identifiers.extend(segment);
            }
        }
    }
    identifiers
}

/// Why the content or length of an existing external binary is not known.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExternalBlobProblem {
    /// The blob lives in a blob store froe was not given: no `--data-store`
    /// names the `FileDataStore` (**R-external-blob-store**).
    NoDataStore(String),
    /// No record exists for this identifier in the named `FileDataStore`.
    NotFound(String),
    /// Oak's `DataStoreBlobStore` fails reading it and `BlobStoreBlob`
    /// rethrows that as an `IllegalArgumentException`.
    Unreadable(String),
}

/// `InMemoryDataRecord.getInstance`: the bytes an in-memory `0x` id
/// carries in hex; `None` for any other id.
fn in_memory_content(identifier: &str) -> Option<Vec<u8>> {
    let name = identifier
        .split_once('#')
        .map_or(identifier, |(name, _)| name);
    let hex = name.strip_prefix("0x")?;
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Opens `path` for reading without following a trailing symlink on Unix.
fn open_nofollow(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// The content of the existing external binary `identifier`, as Oak's
/// `DataStoreBlobStore.getInputStream` reads it: an in-memory `0x` id
/// carries it, any other names a record of the data store.
pub(crate) fn external_content(
    data_store: Option<&DataStore>,
    identifier: &str,
) -> std::result::Result<Vec<u8>, ExternalBlobProblem> {
    if let Some(content) = in_memory_content(identifier) {
        return Ok(content);
    }
    let (path, mut file, metadata) = open_verified_record(data_store, identifier)?;
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.read_to_end(&mut bytes).map_err(|error| {
        ExternalBlobProblem::Unreadable(format!("{identifier}: {}: {error}", path.display()))
    })?;
    Ok(bytes)
}

/// A data-store record opened and verified as a regular file, retaining
/// its byte length and Unix `(dev, ino)` identity so later reopens reject
/// symlinks and file replacements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedRecord {
    path: PathBuf,
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl VerifiedRecord {
    fn from_metadata(path: PathBuf, metadata: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Self {
                path,
                len: metadata.len(),
                dev: metadata.dev(),
                ino: metadata.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                path,
                len: metadata.len(),
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) const fn len(&self) -> u64 {
        self.len
    }

    pub(crate) fn matches_metadata(&self, metadata: &std::fs::Metadata) -> bool {
        if !metadata.file_type().is_file() || metadata.len() != self.len {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if (metadata.dev(), metadata.ino()) != (self.dev, self.ino) {
                return false;
            }
        }
        true
    }

    pub(crate) fn open_verified(&self) -> std::io::Result<File> {
        let file = open_nofollow(&self.path)?;
        let metadata = file.metadata()?;
        if !metadata.file_type().is_file() {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "{} is not a regular file; froe follows no link outside the data store",
                    self.path.display()
                ),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if (metadata.dev(), metadata.ino()) != (self.dev, self.ino) {
                return Err(std::io::Error::new(
                    ErrorKind::InvalidInput,
                    format!(
                        "{} changed identity after verification",
                        self.path.display()
                    ),
                ));
            }
        }
        Ok(file)
    }
}

/// Where the content of the existing external binary `identifier` is, for
/// a reader that seeks: an in-memory `0x` id's bytes, or its verified
/// record in the named data store.
#[derive(Debug)]
pub(crate) enum ExternalSource {
    /// An in-memory id's content.
    InMemory(Vec<u8>),
    /// A verified data-store record file.
    Record(VerifiedRecord),
}

/// [`external_content`] without reading a record: its verified record instead.
pub(crate) fn external_source(
    data_store: Option<&DataStore>,
    identifier: &str,
) -> std::result::Result<ExternalSource, ExternalBlobProblem> {
    if let Some(content) = in_memory_content(identifier) {
        return Ok(ExternalSource::InMemory(content));
    }
    let (path, _, metadata) = open_verified_record(data_store, identifier)?;
    Ok(ExternalSource::Record(VerifiedRecord::from_metadata(
        path, &metadata,
    )))
}

/// `DataStoreBlobStore.getBlobLength`: the length a `#length` id carries,
/// an in-memory id's byte count, or the data-store record's file length.
pub(crate) fn external_length(
    data_store: Option<&DataStore>,
    identifier: &str,
) -> std::result::Result<u64, ExternalBlobProblem> {
    if let Some(length) = identifier
        .rsplit_once('#')
        .and_then(|(_, length)| length.parse::<u64>().ok())
    {
        return Ok(length);
    }
    if let Some(content) = in_memory_content(identifier) {
        return Ok(u64::try_from(content.len()).unwrap_or(u64::MAX));
    }
    let (_, _, metadata) = open_verified_record(data_store, identifier)?;
    Ok(metadata.len())
}

fn io_blob_problem(path: &Path, identifier: &str, error: &std::io::Error) -> ExternalBlobProblem {
    let details = format!("{identifier}: {}: {error}", path.display());
    if error.kind() == ErrorKind::NotFound {
        ExternalBlobProblem::NotFound(details)
    } else {
        ExternalBlobProblem::Unreadable(details)
    }
}

fn check_real_directory(
    path: &Path,
    identifier: &str,
) -> std::result::Result<(), ExternalBlobProblem> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        ExternalBlobProblem::Unreadable(format!("{identifier}: {}: {error}", path.display()))
    })?;
    if !metadata.file_type().is_dir() {
        return Err(ExternalBlobProblem::Unreadable(format!(
            "{identifier}: {} is not a directory; froe follows no link outside the data store",
            path.display()
        )));
    }
    Ok(())
}

fn check_real_bucket_directory(
    path: &Path,
    identifier: &str,
) -> std::result::Result<(), ExternalBlobProblem> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| io_blob_problem(path, identifier, &error))?;
    if !metadata.file_type().is_dir() {
        return Err(ExternalBlobProblem::Unreadable(format!(
            "{identifier}: {} is not a directory; froe follows no link outside the data store",
            path.display()
        )));
    }
    Ok(())
}

fn check_real_file(path: &Path, identifier: &str) -> std::result::Result<(), ExternalBlobProblem> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| io_blob_problem(path, identifier, &error))?;
    if !metadata.file_type().is_file() {
        return Err(ExternalBlobProblem::Unreadable(format!(
            "{identifier}: {} is not a regular file; froe follows no link outside the data store",
            path.display()
        )));
    }
    Ok(())
}

fn open_verified_record(
    data_store: Option<&DataStore>,
    identifier: &str,
) -> std::result::Result<(PathBuf, File, std::fs::Metadata), ExternalBlobProblem> {
    let path = record_file(data_store, identifier)?;
    let file = open_nofollow(&path).map_err(|error| io_blob_problem(&path, identifier, &error))?;
    let metadata = file.metadata().map_err(|error| {
        ExternalBlobProblem::Unreadable(format!("{identifier}: {}: {error}", path.display()))
    })?;
    if !metadata.file_type().is_file() {
        return Err(ExternalBlobProblem::Unreadable(format!(
            "{identifier}: {} is not a regular file; froe follows no link outside the data store",
            path.display()
        )));
    }
    Ok((path, file, metadata))
}

/// The record file of a data-store id in the named data store.
fn record_file(
    data_store: Option<&DataStore>,
    identifier: &str,
) -> std::result::Result<PathBuf, ExternalBlobProblem> {
    let Some(data_store) = data_store else {
        return Err(ExternalBlobProblem::NoDataStore(format!(
            "the binary {identifier} is in an external blob store; name its FileDataStore \
             with --data-store"
        )));
    };
    let name = record_name(identifier).ok_or_else(|| {
        ExternalBlobProblem::Unreadable(format!("{identifier} names no data-store record"))
    })?;
    let shadows = std::iter::successors(data_store.shadow.as_deref(), |shadow| {
        shadow.parent.as_deref()
    });
    for shadow_root in shadows.filter_map(Shadow::root_dir) {
        let shadowed = shadow_root.join(name);
        match std::fs::symlink_metadata(&shadowed) {
            Ok(metadata) if metadata.file_type().is_file() => {
                check_real_directory(&shadow_root, identifier)?;
                return Ok(shadowed);
            }
            Ok(_) => {
                return Err(ExternalBlobProblem::Unreadable(format!(
                    "{identifier}: {} is not a regular file; froe follows no link outside the data store",
                    shadowed.display()
                )));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ExternalBlobProblem::Unreadable(format!(
                    "{identifier}: {}: {error}",
                    shadowed.display()
                )));
            }
        }
    }
    check_real_directory(&data_store.root, identifier)?;
    let mut current = data_store.root.clone();
    for level in 0..3 {
        current = current.join(&name[level * 2..level * 2 + 2]);
        check_real_bucket_directory(&current, identifier)?;
    }
    let path = current.join(name);
    check_real_file(&path, identifier)?;
    Ok(path)
}

/// The record name of a data-store id: its hex digest (SHA-256, or the
/// SHA-1 of older stores) before any `#length`. `None` for an in-memory
/// `0x` id or anything else, which names no file.
fn record_name(identifier: &str) -> Option<&str> {
    let name = identifier
        .split_once('#')
        .map_or(identifier, |(name, _)| name);
    let hex = name
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    (hex && (name.len() == 40 || name.len() == 64)).then_some(name)
}

/// `root/name[0..2]/name[2..4]/name[4..6]/name`.
fn record_path(root: &Path, name: &str) -> PathBuf {
    root.join(&name[0..2])
        .join(&name[2..4])
        .join(&name[4..6])
        .join(name)
}

#[cfg(test)]
#[path = "data_store_tests.rs"]
mod tests;
