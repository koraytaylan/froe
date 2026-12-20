//! Binary values from files and inline content, streamed into the segment
//! records Oak's `SegmentWriter` lays out: a small or medium value record
//! below 16 512 bytes, a list of 4 KiB block records above it. Nothing
//! holds the whole value: the stream is read in bounded chunks, counted and
//! checksummed on the way.
//!
//! A store configured with an external blob store keeps a large new binary
//! in the blob store, not in a segment. With a `FileDataStore` named
//! ([`super::data_store`]), a binary of at least 16 512 bytes goes there
//! and the segment holds its id (`write-registration-and-blobs.md` §6.5);
//! without one, a store whose archives show external references refuses
//! new binary content (§6.2, **R-external-blob-store**). Existing external
//! references are carried by identity.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::checksum::Crc32;
use crate::content::provider::SegmentProvider;
use crate::content::value::BinaryValue;
use crate::error::Result;
use crate::segment::record::RecordIdentifier;
use crate::sha256::Sha256;
use crate::tar_archive::TarArchiveReader;
use crate::writer::content_edit::model::{
    BinarySource, NodeSpec, NodeTypeSource, NodeTypeTemplate, Operation, TypedProperty, TypedValue,
    UserAction,
};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::record_writer::{MEDIUM_VALUE_LIMIT, RecordWriter, SegmentSink};

use super::EditTree;
use super::data_store::DataStore;

mod precondition;
mod retry;

/// One SHA-256 per source path, shared across the plan's trial commits,
/// conversions and writes. Once sealed, even the first read of an
/// unplanned source fails. The file itself is outside the repository lock.
#[derive(Clone, Debug, Default)]
pub(crate) struct BinaryFiles {
    digests: Arc<Mutex<HashMap<PathBuf, [u8; 32]>>>,
    read_external_record: Arc<std::sync::atomic::AtomicBool>,
    sealed: bool,
}

impl BinaryFiles {
    /// Use exactly the streams consumed by the plan, in a reproducible order.
    pub(in crate::writer::content_edit) fn visit_digests(
        &self,
        mut visit: impl FnMut(&Path, &[u8; 32]),
    ) {
        let digests = self
            .digests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut entries: Vec<_> = digests.iter().collect();
        entries.sort_unstable_by_key(|(path, _)| *path);
        for (path, digest) in entries {
            visit(path, digest);
        }
    }

    pub(crate) fn seal(&mut self) {
        self.sealed = true;
    }

    /// Empty plans skip session replay. Re-read their inputs here so a
    /// file that made a set redundant still has to match the locked plan.
    pub(in crate::writer::content_edit) fn recheck(&self) -> EditResult<()> {
        let mut paths = Vec::new();
        self.visit_digests(|path, _| paths.push(path.to_owned()));
        for path in paths {
            self.recheck_file(&path)?;
        }
        Ok(())
    }

    fn recheck_file(&self, path: &Path) -> EditResult<()> {
        check_binary_file(path)?;
        std::io::copy(&mut self.open(path)?, &mut std::io::sink())
            .map_err(crate::error::Error::from)?;
        Ok(())
    }

    /// Hash the stream the consumer actually reads. A separate check of
    /// the path before staging would still let a replacement slip through.
    pub(super) fn open<'file>(&'file self, path: &'file Path) -> Result<impl Read + 'file> {
        let file = std::fs::File::open(path).map_err(|error| {
            crate::error::Error::InputOutput(std::io::Error::new(
                error.kind(),
                format!("{}: {error}", path.display()),
            ))
        })?;
        Ok(BinaryFile {
            reader: BufReader::new(file),
            path,
            files: self,
            digest: Sha256::new(),
        })
    }

    /// A JCR conversion that needs the whole value as text.
    pub(super) fn read(&self, path: &Path) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.open(path)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    pub(in crate::writer::content_edit::tree) fn check(
        &self,
        path: &Path,
        digest: [u8; 32],
    ) -> std::io::Result<()> {
        let mut digests = self
            .digests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match digests.get(path) {
            Some(expected) if *expected == digest => Ok(()),
            None if !self.sealed => {
                digests.insert(path.to_owned(), digest);
                Ok(())
            }
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "{}: binary file differs from the planned content",
                    path.display()
                ),
            )),
        }
    }
}

fn check_binary_file(path: &Path) -> EditResult<()> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        EditError::rule("binary-file", path.display().to_string(), error.to_string())
    })?;
    if !metadata.is_file() {
        return Err(EditError::rule(
            "binary-file",
            path.display().to_string(),
            "is not a regular file",
        ));
    }
    Ok(())
}

/// Consumers drain the file, including the data-store writer before it
/// places its temporary record (§6.5). Reject a mismatch at that EOF so
/// even a batch with no head move cannot place the replacement.
struct BinaryFile<'file> {
    reader: BufReader<std::fs::File>,
    path: &'file Path,
    files: &'file BinaryFiles,
    digest: Sha256,
}

impl Read for BinaryFile<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.reader.read(buffer)?;
        if read == 0 && !buffer.is_empty() {
            self.files.check(self.path, self.digest.clone().finish())?;
        } else {
            self.digest.update(&buffer[..read]);
        }
        Ok(read)
    }
}

/// Reuse the base property when every value matches in order. A named
/// data store still externalizes a new large binary, even if the same
/// bytes already exist in segments (write-registration-and-blobs.md §6.5).
pub(super) fn assignment_matches(
    provider: &dyn SegmentProvider,
    session: Option<&SessionValues>,
    base: Option<&TypedProperty>,
    value: Option<&TypedProperty>,
) -> Result<bool> {
    let (Some(session), Some(base), Some(value)) = (session, base, value) else {
        return Ok(base == value);
    };
    if base.property_type() != crate::content::property::PropertyType::Binary
        || value.property_type() != base.property_type()
    {
        return Ok(base == value);
    }
    if base.is_multiple() != value.is_multiple() || base.values().len() != value.values().len() {
        return Ok(false);
    }
    for (stored, supplied) in base.values().iter().zip(value.values()) {
        let (TypedValue::Binary(left), TypedValue::Binary(right)) = (stored, supplied) else {
            return Ok(false);
        };
        if session.data_store().is_some()
            && let BinarySource::Preserved { length, .. } = left
            && *length >= MEDIUM_VALUE_LIMIT as u64
            && matches!(right, BinarySource::File(_) | BinarySource::Inline(_))
        {
            return Ok(false);
        }
        if !sources_equal(provider, &session.binary_files, left, right)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// External references match by identity. Segment values may have
/// different record identifiers even when their bytes agree.
pub(super) fn sources_equal(
    provider: &dyn SegmentProvider,
    files: &BinaryFiles,
    left: &BinarySource,
    right: &BinarySource,
) -> Result<bool> {
    use BinarySource::{External, File, Inline, Preserved};
    match (left, right) {
        (External { .. }, _) | (_, External { .. }) | (Inline(_), Inline(_)) => {
            return Ok(left == right);
        }
        (
            Preserved { record, length },
            Preserved {
                record: other,
                length: size,
            },
        ) => {
            return Ok(length == size
                && crate::content::value::inline_binary_contents_equal(
                    provider, *record, *other, *length,
                )?);
        }
        _ => {}
    }
    let mut first = source_reader(provider, files, left)?;
    let mut second = source_reader(provider, files, right)?;
    let equal = streams_equal(&mut first, &mut second)?;
    // A mismatch can also affect the plan. Only EOF pins or verifies
    // the file, even when a later operation replaces this property.
    if !equal {
        if matches!(left, File(_)) {
            std::io::copy(&mut first, &mut std::io::sink())?;
        }
        if matches!(right, File(_)) {
            std::io::copy(&mut second, &mut std::io::sink())?;
        }
    }
    Ok(equal)
}

fn source_reader<'source>(
    provider: &'source dyn SegmentProvider,
    files: &'source BinaryFiles,
    source: &'source BinarySource,
) -> Result<Box<dyn Read + 'source>> {
    match source {
        BinarySource::Inline(bytes) => Ok(Box::new(bytes.as_slice())),
        BinarySource::File(path) => Ok(Box::new(files.open(path)?)),
        BinarySource::Preserved { record, .. } => Ok(Box::new(crate::content::read_binary_stream(
            provider, *record,
        )?)),
        BinarySource::External { identifier } => {
            Err(crate::error::Error::ExternalBinaryContentUnavailable {
                blob_identifier: identifier.clone(),
            })
        }
    }
}

/// Reads may stop at different boundaries, particularly the 4 KiB
/// boundaries of a segment value. Consume only the common prefix.
fn streams_equal(left: impl Read, right: impl Read) -> Result<bool> {
    let mut first = BufReader::new(left);
    let mut second = BufReader::new(right);
    loop {
        let left = first.fill_buf()?;
        let right = second.fill_buf()?;
        let count = left.len().min(right.len());
        if count == 0 {
            return Ok(left.is_empty() && right.is_empty());
        }
        if left[..count] != right[..count] {
            return Ok(false);
        }
        first.consume(count);
        second.consume(count);
    }
}

/// Counts and checksums what passes through.
struct Measured<Inner> {
    inner: Inner,
    length: u64,
    checksum: Crc32,
}

impl<Inner: Read> Read for Measured<Inner> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.length += read as u64;
        self.checksum.update(&buffer[..read]);
        Ok(read)
    }
}

/// Streams `reader` into a binary value, returning its record, length and
/// CRC32.
pub(super) fn write_stream<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    reader: impl Read,
) -> Result<(RecordIdentifier, u64, u32)> {
    let mut measured = Measured {
        inner: reader,
        length: 0,
        checksum: Crc32::new(),
    };
    let record = writer.write_binary_stream(&mut measured)?;
    Ok((record, measured.length, measured.checksum.finish()))
}

/// A binary written by [`write_binary_value`].
#[derive(Debug)]
pub(super) struct StoredBinary {
    /// The value record: inline content or an external id.
    pub(super) record: RecordIdentifier,
    /// The content length.
    pub(super) length: u64,
    /// The content's CRC32.
    pub(super) crc32: u32,
    /// The external id, when the binary went to the data store.
    pub(super) blob_identifier: Option<String>,
}

/// Streams `reader` into a binary value: into the segment, or with a data
/// store, from 16 512 bytes on into an external id (§6.5).
pub(super) fn write_binary_value<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    reader: impl Read,
    data_store: Option<&DataStore>,
) -> Result<StoredBinary> {
    let Some(data_store) = data_store else {
        let (record, length, crc32) = write_stream(writer, reader)?;
        return Ok(StoredBinary {
            record,
            length,
            crc32,
            blob_identifier: None,
        });
    };
    stage_binary(reader, data_store)?.write(writer)
}

/// The result of `ValueFactory.createBinary` (§6.5). An external value
/// already has its final id, whether the store kept it in a shadow, placed
/// it durably or encoded the content in a `0x` id.
enum StagedBinary {
    Segment(Vec<u8>),
    External {
        identifier: String,
        length: u64,
        crc32: u32,
    },
}

impl StagedBinary {
    fn write<Sink: SegmentSink>(&self, writer: &mut RecordWriter<Sink>) -> Result<StoredBinary> {
        match self {
            Self::Segment(bytes) => Ok(StoredBinary {
                record: writer.write_binary_content(bytes)?,
                length: bytes.len() as u64,
                crc32: crate::checksum::crc32(bytes),
                blob_identifier: None,
            }),
            Self::External {
                identifier,
                length,
                crc32,
            } => Ok(StoredBinary {
                record: writer.write_external_binary_identifier(identifier)?,
                length: *length,
                crc32: *crc32,
                blob_identifier: Some(identifier.clone()),
            }),
        }
    }
}

/// Measure the same stream that the store hashes. For a file, reaching
/// EOF also checks the session's digest before a record can be placed.
fn stage_binary(mut reader: impl Read, data_store: &DataStore) -> Result<StagedBinary> {
    let wanted = data_store.prefix_length().max(MEDIUM_VALUE_LIMIT as u64);
    let mut prefix = Vec::new();
    (&mut reader).take(wanted).read_to_end(&mut prefix)?;
    if prefix.len() < MEDIUM_VALUE_LIMIT {
        return Ok(StagedBinary::Segment(prefix));
    }
    let mut checksum = Crc32::new();
    checksum.update(&prefix);
    let mut measured = Measured {
        inner: reader,
        length: prefix.len() as u64,
        checksum,
    };
    let identifier = data_store.identifier(&prefix, &mut measured)?;
    #[cfg(test)]
    EXTERNAL_BYTES.set(EXTERNAL_BYTES.get() + measured.length);
    Ok(StagedBinary::External {
        identifier,
        length: measured.length,
        crc32: measured.checksum.finish(),
    })
}

#[cfg(test)]
thread_local! {
    static EXTERNAL_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Keys borrow the batch input. The overlay can clone or move a property,
/// so use exact contents for inline inputs and the pinned path for files.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum BinaryInput<'source> {
    File(&'source Path),
    Inline(&'source [u8]),
}

impl BinaryInput<'_> {
    pub(super) fn write<Sink: SegmentSink>(
        self,
        writer: &mut RecordWriter<Sink>,
        files: &BinaryFiles,
        created: Option<&CreatedBinaries<'_>>,
    ) -> Result<StoredBinary> {
        if let Some(staged) = created.and_then(|created| created.values.get(&self)) {
            return staged.write(writer);
        }
        // A conversion can first create a binary at save. Short inputs
        // are also streamed here so many small files do not accumulate
        // their contents in memory while applying the operations.
        let store = created.map(|created| created.store);
        match self {
            Self::File(path) => write_binary_value(writer, files.open(path)?, store),
            Self::Inline(bytes) => write_binary_value(writer, bytes, store),
        }
    }
}

/// Explicit external values created by one save, scoped to that save's
/// store. Trials, planning and apply each stage and check their own inputs.
/// The creation log is separate: repeated and overwritten values still
/// contribute one event per call in operation order (§6.5, §6.7).
pub(crate) struct CreatedBinaries<'source> {
    store: &'source DataStore,
    files: &'source BinaryFiles,
    values: HashMap<BinaryInput<'source>, StagedBinary>,
}

impl<'source> CreatedBinaries<'source> {
    pub(crate) fn new(store: &'source DataStore, files: &'source BinaryFiles) -> Self {
        Self {
            store,
            files,
            values: HashMap::new(),
        }
    }

    pub(crate) fn create(
        &mut self,
        operation: &'source Operation,
        identifiers: &mut Vec<String>,
    ) -> Result<()> {
        match operation {
            Operation::Set { property, .. }
            | Operation::UserManagement {
                action: UserAction::SetProperty { property, .. },
                ..
            } => self.create_property(property, identifiers),
            Operation::AddNode { node, .. } => self.create_node(node, identifiers),
            Operation::RegisterNodeTypes {
                source: NodeTypeSource::Templates { types, .. },
            } => self.create_defaults(types, identifiers),
            _ => Ok(()),
        }
    }

    /// Template builders create binary defaults in declaration order.
    pub(crate) fn create_defaults(
        &mut self,
        templates: &'source [NodeTypeTemplate],
        identifiers: &mut Vec<String>,
    ) -> Result<()> {
        for property in templates.iter().flat_map(|template| &template.properties) {
            if let Some(values) = &property.default_values {
                self.create_property(values, identifiers)?;
            }
        }
        Ok(())
    }

    fn create_node(
        &mut self,
        node: &'source NodeSpec,
        identifiers: &mut Vec<String>,
    ) -> Result<()> {
        for (_, property) in &node.properties {
            self.create_property(property, identifiers)?;
        }
        for (_, child) in &node.children {
            self.create_node(child, identifiers)?;
        }
        Ok(())
    }

    fn create_property(
        &mut self,
        property: &'source TypedProperty,
        identifiers: &mut Vec<String>,
    ) -> Result<()> {
        for value in property.values() {
            let (input, staged) = match value {
                TypedValue::Binary(BinarySource::Inline(bytes)) => (
                    BinaryInput::Inline(bytes),
                    stage_binary(bytes.as_slice(), self.store)?,
                ),
                TypedValue::Binary(BinarySource::File(path)) => (
                    BinaryInput::File(path),
                    stage_binary(self.files.open(path)?, self.store)?,
                ),
                _ => continue,
            };
            if let StagedBinary::External { identifier, .. } = &staged {
                identifiers.push(identifier.clone());
                self.values.insert(input, staged);
            }
        }
        Ok(())
    }
}

/// A storage-only replay creates values without a subsequent save.
pub(crate) fn create_binaries(
    operation: &Operation,
    data_store: &DataStore,
    files: &BinaryFiles,
) -> Result<Vec<String>> {
    let mut identifiers = Vec::new();
    CreatedBinaries::new(data_store, files).create(operation, &mut identifiers)?;
    Ok(identifiers)
}

/// Whether the store's archives record external binary references — the
/// mark of a repository configured with an external blob store.
#[must_use]
pub(crate) fn uses_external_blob_store(archives: &[TarArchiveReader]) -> bool {
    archives.iter().any(|archive| {
        archive.binary_references().is_some_and(|references| {
            references.generations.iter().any(|generation| {
                generation
                    .segments
                    .iter()
                    .any(|(_, identifiers)| !identifiers.is_empty())
            })
        })
    })
}

pub(super) fn external_store_required() -> EditError {
    EditError::rule(
        "R-external-blob-store",
        "/",
        "the store keeps binaries in an external blob store: name its FileDataStore \
                     root with --data-store (a cloud data store, S3 or Azure, cannot be written \
                     offline, as Oak itself cannot open it without the service); existing \
                     binaries can be carried by record or blob identifier",
    )
}

impl EditTree<'_> {
    /// The newly externalized conversions in this save, in segment-write order.
    pub(crate) fn track_converted_binaries(
        &self,
        binaries: &[super::WrittenBinary],
        ids: &mut Vec<String>,
    ) -> Result<()> {
        for binary in binaries {
            if let Some(id) = &binary.blob_identifier
                && let Some(super::NodeView::Edited(node)) = self.view(&binary.path)?
                && node
                    .converted_binaries
                    .as_ref()
                    .is_some_and(|names| names.contains(&binary.property))
            {
                ids.push(id.clone());
            }
        }
        Ok(())
    }

    /// Checks each binary source before the property is set.
    /// Refuses a `{"record":…}` binary that is not an inline binary of the
    /// stated length here: writing an identifier the store cannot resolve
    /// would publish a dangling reference.
    pub(crate) fn check_binaries(&self, property: &TypedProperty) -> EditResult<()> {
        self.validate_binary_sources(property)?;
        for value in property.values() {
            if let TypedValue::Binary(BinarySource::External { identifier }) = value {
                DataStore::verify_reference(
                    self.values.data_store(),
                    identifier,
                    Some(&self.values.binary_files),
                )
                .map_err(|error| {
                    EditError::rule("R-external-blob-store", "/", error.to_string())
                })?;
                if !identifier.starts_with("0x") {
                    // A redundant assignment can leave a storage-only plan.
                    // Revalidate this input even when no segment will be written.
                    self.values
                        .binary_files
                        .read_external_record
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        if self.values.external_blob_store_unnamed()
            && property.values().iter().any(|value| {
                matches!(
                    value,
                    TypedValue::Binary(BinarySource::File(_) | BinarySource::Inline(_))
                )
            })
        {
            return Err(external_store_required());
        }
        Ok(())
    }

    /// A test may read bytes without permission to create a new binary.
    fn validate_binary_sources(&self, property: &TypedProperty) -> EditResult<()> {
        for value in property.values() {
            if let TypedValue::Binary(BinarySource::File(path)) = value {
                check_binary_file(path)?;
                continue;
            }
            let TypedValue::Binary(BinarySource::Preserved { record, length }) = value else {
                continue;
            };
            let found = match crate::content::value::read_binary_value(self.provider, *record) {
                Ok(BinaryValue::Inline { length: stored, .. }) if stored == *length => continue,
                Ok(BinaryValue::Inline { length: stored, .. }) => {
                    format!("an inline binary of {stored} bytes")
                }
                Ok(BinaryValue::External { .. }) => "an external binary reference".to_owned(),
                Err(error) => format!("unreadable: {error}"),
            };
            return Err(EditError::refused(EditProblem::BinaryRecordMismatch {
                record: *record,
                found,
            }));
        }
        Ok(())
    }

    /// Refuses every operation that writes new binary content, for a store
    /// whose binaries live in an external blob store.
    pub fn refuse_new_binaries(&mut self) {
        self.values.refuse_new_binaries();
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::write_stream;
    use crate::content::value::{read_binary_content, read_value_length};
    use crate::writer::content_edit::fixture::writer;

    /// A generated stream that records the largest read it was asked for.
    struct Generated {
        remaining: u64,
        position: u64,
        largest_request: usize,
    }

    impl Read for Generated {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.largest_request = self.largest_request.max(buffer.len());
            let count = (buffer.len() as u64).min(self.remaining) as usize;
            for byte in &mut buffer[..count] {
                *byte = (self.position % 251) as u8;
                self.position += 1;
            }
            self.remaining -= count as u64;
            Ok(count)
        }
    }

    fn content(length: usize) -> Vec<u8> {
        (0..length).map(|index| (index % 251) as u8).collect()
    }

    #[test]
    fn external_files_are_streamed_once_per_trial_or_commit() {
        use crate::writer::content_edit::operation_tests::{
            Scratch, set_binary_file, write_edit_fixture,
        };
        use crate::writer::content_edit::{DataStoreOptions, EditOptions, PreparedEdit};

        let scratch = Scratch::new("external-file-passes");
        let store = scratch.0.join("store");
        let records = scratch.0.join("records");
        let input = scratch.0.join("input.bin");
        let bytes = content(256 * 1024 + 7);
        let length = bytes.len() as u64;
        std::fs::write(&input, &bytes).unwrap();
        std::fs::create_dir(&records).unwrap();
        write_edit_fixture(&store);
        super::EXTERNAL_BYTES.set(0);
        let prepared = PreparedEdit::prepare(
            &store,
            vec![set_binary_file("/content/page", "data", &input)],
            EditOptions {
                data_store: Some(DataStoreOptions::new(&records)),
                ..EditOptions::default()
            },
        )
        .unwrap();
        // Automatic versioning runs a private trial before each pass.
        assert_eq!(super::EXTERNAL_BYTES.replace(0), 2 * length);
        assert_eq!(std::fs::read_dir(&records).unwrap().count(), 0);
        let planned = prepared.plan().staged.binaries.clone();
        let applied = prepared.apply().unwrap();
        assert_eq!(super::EXTERNAL_BYTES.replace(0), 2 * length);
        assert_eq!(applied.staged.binaries, planned);
        let [binary] = planned.as_slice() else {
            panic!("expected the file's binary report");
        };
        assert_eq!(binary.length, length);
        assert_eq!(binary.crc32, crate::checksum::crc32(&bytes));
        let identifier = binary.blob_identifier.as_ref().unwrap();
        assert_eq!(
            applied.staged.created_binaries,
            std::slice::from_ref(identifier)
        );
        let data = super::DataStore::open(&DataStoreOptions::new(records), &[]).unwrap();
        assert_eq!(
            crate::writer::content_edit::tree::external_content(Some(&data), identifier).unwrap(),
            bytes
        );
    }

    #[test]
    fn inline_inputs_keep_repeated_and_overwritten_creation_events() {
        use crate::writer::content_edit::operation_tests::{Scratch, write_edit_fixture};
        use crate::writer::content_edit::{
            BinarySource, ContentPath, DataStoreOptions, EditOptions, Operation, TypedProperty,
            TypedValue, apply_edit,
        };

        let scratch = Scratch::new("external-inline-passes");
        let store = scratch.0.join("store");
        let records = scratch.0.join("records");
        std::fs::create_dir(&records).unwrap();
        write_edit_fixture(&store);
        let set = |name: &str, byte: u8| Operation::Set {
            path: ContentPath::parse("/content/page").unwrap(),
            name: name.to_owned(),
            property: TypedProperty::single(TypedValue::Binary(BinarySource::Inline(vec![
                byte;
                16_512
            ]))),
        };
        super::EXTERNAL_BYTES.set(0);
        let outcome = apply_edit(
            &store,
            vec![set("first", 1), set("first", 2), set("second", 1)],
            EditOptions {
                auto_version: false,
                data_store: Some(DataStoreOptions {
                    min_record_length: 16_512,
                    length_in_id: false,
                    directory: records,
                }),
                ..EditOptions::default()
            },
        )
        .unwrap();
        assert_eq!(super::EXTERNAL_BYTES.replace(0), 2 * 3 * 16_512);
        let first = format!("0x{}", "01".repeat(16_512));
        let second = format!("0x{}", "02".repeat(16_512));
        assert_eq!(
            outcome.staged.created_binaries,
            [first.clone(), second.clone(), first.clone()]
        );
        for binary in &outcome.staged.binaries {
            let expected = if binary.property == "first" {
                &second
            } else {
                &first
            };
            assert_eq!(binary.blob_identifier.as_ref(), Some(expected));
        }
        assert_eq!(outcome.staged.binaries.len(), 2);
    }

    #[test]
    fn binaries_at_each_size_class_boundary_read_back_identical() {
        for length in [
            0usize,
            1,
            127,
            128,
            16_511,
            16_512,
            16_513,
            20_480,
            20_481,
            65_536,
            1 << 20,
        ] {
            let bytes = content(length);
            let mut writer = writer();
            let (record, written, crc32) = write_stream(&mut writer, bytes.as_slice()).unwrap();
            let store = writer.finish().unwrap();
            assert_eq!(written, length as u64);
            assert_eq!(crc32, crate::checksum::crc32(&bytes));
            assert_eq!(read_value_length(&store, record).unwrap(), length as u64);
            assert_eq!(
                read_binary_content(&store, record).unwrap(),
                bytes,
                "{length}"
            );
        }
    }

    #[test]
    fn a_large_stream_is_read_in_bounded_chunks() {
        const LENGTH: u64 = 24 << 20;
        let mut source = Generated {
            remaining: LENGTH,
            position: 0,
            largest_request: 0,
        };
        let mut writer = writer();
        let (record, written, _) = write_stream(&mut writer, &mut source).unwrap();
        let store = writer.finish().unwrap();
        assert_eq!(written, LENGTH);
        // The probe for the medium limit is the largest read; everything
        // after it moves one 4 KiB block at a time.
        assert!(
            source.largest_request <= 1 << 15,
            "asked for {} bytes at once",
            source.largest_request
        );
        assert_eq!(read_value_length(&store, record).unwrap(), LENGTH);
        let mut stream = crate::content::read_binary_stream(&store, record).unwrap();
        let mut position = 0u64;
        let mut chunk = vec![0u8; 1 << 16];
        loop {
            let read = stream.read(&mut chunk).unwrap();
            if read == 0 {
                break;
            }
            for byte in &chunk[..read] {
                assert_eq!(*byte, (position % 251) as u8);
                position += 1;
            }
        }
        assert_eq!(position, LENGTH);
    }
}
