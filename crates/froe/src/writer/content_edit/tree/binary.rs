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
    BinarySource, NodeTypeSource, NodeTypeTemplate, TypedProperty, TypedValue,
};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::record_writer::{MEDIUM_VALUE_LIMIT, RecordWriter, SegmentSink};

use super::EditTree;
use super::data_store::DataStore;

mod precondition;

/// One SHA-256 per source path, shared across the plan's trial commits,
/// conversions and writes. Once sealed, even the first read of an
/// unplanned source fails. The file itself is outside the repository lock.
#[derive(Clone, Debug, Default)]
pub(crate) struct BinaryFiles {
    digests: Arc<Mutex<HashMap<PathBuf, [u8; 32]>>>,
    compared_record: Arc<std::sync::atomic::AtomicBool>,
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

    fn check(&self, path: &Path, digest: [u8; 32]) -> std::io::Result<()> {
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
    let mut measured = Measured {
        inner: reader,
        length: 0,
        checksum: Crc32::new(),
    };
    let wanted = data_store.prefix_length().max(MEDIUM_VALUE_LIMIT as u64);
    let mut prefix = Vec::new();
    (&mut measured).take(wanted).read_to_end(&mut prefix)?;
    let (record, blob_identifier) = if prefix.len() < MEDIUM_VALUE_LIMIT {
        (writer.write_binary_content(&prefix)?, None)
    } else {
        let identifier = data_store.identifier(&prefix, &mut measured)?;
        (
            writer.write_external_binary_identifier(&identifier)?,
            Some(identifier),
        )
    };
    Ok(StoredBinary {
        record,
        length: measured.length,
        crc32: measured.checksum.finish(),
        blob_identifier,
    })
}

/// Collects the data-store ids for the binary values of one JCR property.
fn create_property_binaries(
    property: &TypedProperty,
    data_store: &DataStore,
    files: &BinaryFiles,
    ids: &mut Vec<String>,
) -> Result<()> {
    for value in property.values() {
        let TypedValue::Binary(source) = value else {
            continue;
        };
        let identifier = match source {
            BinarySource::Inline(bytes) => create_binary(bytes.as_slice(), data_store)?,
            BinarySource::File(path) => create_binary(files.open(path)?, data_store)?,
            BinarySource::Preserved { .. } | BinarySource::External { .. } => None,
        };
        ids.extend(identifier);
    }
    Ok(())
}

/// Template builders create their binary default values in declaration order.
pub(crate) fn create_default_binaries(
    templates: &[NodeTypeTemplate],
    store: &DataStore,
    files: &BinaryFiles,
    ids: &mut Vec<String>,
) -> Result<()> {
    for property in templates.iter().flat_map(|template| &template.properties) {
        if let Some(values) = &property.default_values {
            create_property_binaries(values, store, files, ids)?;
        }
    }
    Ok(())
}

/// The data-store ids `ValueFactory.createBinary` gives the new binary
/// values `operation` sets, in the order the JCR calls that stand for it
/// create them (`write-registration-and-blobs.md` §6.5): property values
/// in order, new nodes depth first and template defaults in declaration
/// order. A binary of at least 16 512 bytes is written to
/// `data_store` there and then — `SegmentWriter.writeStream` hands it to
/// the blob store — whether or not the value is still in the tree when the
/// session saves; a shorter one stays in a segment and has no id.
pub(crate) fn create_binaries(
    operation: &crate::writer::content_edit::model::Operation,
    data_store: &DataStore,
    files: &BinaryFiles,
) -> Result<Vec<String>> {
    use crate::writer::content_edit::model::{NodeSpec, Operation, UserAction};

    fn spec_ids(
        spec: &NodeSpec,
        data_store: &DataStore,
        files: &BinaryFiles,
        ids: &mut Vec<String>,
    ) -> Result<()> {
        for (_, property) in &spec.properties {
            create_property_binaries(property, data_store, files, ids)?;
        }
        for (_, child) in &spec.children {
            spec_ids(child, data_store, files, ids)?;
        }
        Ok(())
    }

    let mut ids = Vec::new();
    match operation {
        Operation::Set { property, .. }
        | Operation::UserManagement {
            action: UserAction::SetProperty { property, .. },
            ..
        } => create_property_binaries(property, data_store, files, &mut ids)?,
        Operation::AddNode { node, .. } => spec_ids(node, data_store, files, &mut ids)?,
        Operation::RegisterNodeTypes {
            source: NodeTypeSource::Templates { types, .. },
        } => {
            create_default_binaries(types, data_store, files, &mut ids)?;
        }
        _ => {}
    }
    Ok(ids)
}

/// `SegmentWriter.writeStream` over `reader` with `data_store` as the blob
/// store: the data-store id of a binary of at least 16 512 bytes, written
/// (or, for a run that only hashes, computed); `None` for a shorter one.
fn create_binary(reader: impl Read, data_store: &DataStore) -> Result<Option<String>> {
    let mut reader = reader;
    let wanted = data_store.prefix_length().max(MEDIUM_VALUE_LIMIT as u64);
    let mut prefix = Vec::new();
    (&mut reader).take(wanted).read_to_end(&mut prefix)?;
    if prefix.len() < MEDIUM_VALUE_LIMIT {
        return Ok(None);
    }
    data_store.identifier(&prefix, &mut reader).map(Some)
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
