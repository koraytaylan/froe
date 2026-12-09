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

use std::io::Read;

use crate::checksum::Crc32;
use crate::error::Result;
use crate::segment::record::RecordIdentifier;
use crate::tar_archive::TarArchiveReader;
use crate::writer::content_edit::model::{BinarySource, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::record_writer::{MEDIUM_VALUE_LIMIT, RecordWriter, SegmentSink};

use super::EditTree;
use super::data_store::DataStore;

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

impl EditTree<'_> {
    /// Refuses every operation that writes new binary content, for a store
    /// whose binaries live in an external blob store.
    pub fn refuse_new_binaries(&mut self) {
        self.new_binaries_refused = true;
    }

    /// The checks a new binary value needs before anything is written: the
    /// store can take new binaries (in segments, or in a named data store),
    /// and a file source is a readable regular file.
    pub(super) fn check_new_binaries(&self, property: &TypedProperty) -> EditResult<()> {
        for value in property.values() {
            let TypedValue::Binary(source) = value else {
                continue;
            };
            let new = match source {
                BinarySource::File(path) => {
                    match std::fs::metadata(path) {
                        Ok(metadata) if metadata.is_file() => {}
                        Ok(_) => {
                            return Err(EditError::rule(
                                "binary-file",
                                path.display().to_string(),
                                "is not a regular file",
                            ));
                        }
                        Err(error) => {
                            return Err(EditError::rule(
                                "binary-file",
                                path.display().to_string(),
                                error.to_string(),
                            ));
                        }
                    }
                    true
                }
                BinarySource::Inline(_) => true,
                BinarySource::Preserved { .. } | BinarySource::External { .. } => false,
            };
            if new && self.new_binaries_refused {
                return Err(EditError::rule(
                    "R-external-blob-store",
                    "/",
                    "the store keeps binaries in an external blob store: name its FileDataStore \
                     root with --data-store (a cloud data store, S3 or Azure, cannot be written \
                     offline, as Oak itself cannot open it without the service); existing \
                     binaries can be carried by record or blob identifier",
                ));
            }
        }
        Ok(())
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
