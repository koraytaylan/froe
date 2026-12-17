//! A `BINARY` value held outside the segment store, as Oak 1.90.0 reads
//! it for a query and for the JCR caller of the pinned image, with its
//! binaries in a `FileDataStore` (probe follow-up 2 of plan 0013, closing
//! what task 1365 handed on).
//!
//! Probed in the pinned image: a JCR repository over a segment store built
//! with a `DataStoreBlobStore` over a `FileDataStore`, one 20000-byte
//! binary written to the data store (`tests/fixtures/query-probe-follow-up-2`,
//! the `ext` lines of `out/out.tsv`). Three readers differ.
//!
//! * **A string read** (`getValue(Type.STRING)`: `Value.getString()`, a
//!   multi-valued column's `Row.getValues()`, `LIKE`, `LOWER`, `UPPER`, any
//!   conversion to a non-binary type) goes through
//!   `SegmentReader.readString` over the binary's own record, never
//!   through the blob store. `SegmentData.readLength` takes the record's
//!   first eight bytes as a long length, so it throws
//!   `IllegalStateException("String is too long: <n>; possibly trying to
//!   read a BLOB using getString; can not convert BLOB to String")`, data
//!   store or not ([`read_string_error`]).
//! * **The content** (`getValue(Type.BINARY)`'s stream: a binary
//!   comparison, `Binary.getStream()`) is read from the data store
//!   ([`content`]).
//! * **The length** (`LENGTH`, `Property.getLength()`) is
//!   `DataStoreBlobStore.getBlobLength`: the `#<length>` the identifier
//!   carries, without reading the record ([`length`]).
//!
//! An S3 or Azure data store's identifiers have a `FileDataStore`'s form,
//! so the store a record is in cannot be told from its identifier: froe
//! reads a record from the named `--data-store` directory and refuses
//! (`R-query-external-blob`) when none is named or the record is not in
//! it, as the Lucene index files' reader does (task 1304).

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::index::lucene::directory::QUERY_EXTERNAL_BLOB_RULE;
use crate::query::QueryError;
use crate::query::indexes::property::STORE_UNREADABLE_RULE;

/// `java.lang.IllegalStateException`.
const ILLEGAL_STATE: &str = "java.lang.IllegalStateException";
/// `SegmentWriter`'s `MAX_MEDIUM_LENGTH_VALUE`: `(1 << 14) + (1 << 7)`.
const MAX_MEDIUM_LENGTH_VALUE: u64 = (1 << 14) + (1 << 7);
/// `Segment.BLOB_ID_SMALL_LIMIT`: an identifier shorter than this (in
/// UTF-8 bytes) is written inline in a short blob-id record
/// (`1110xxxx`, the length in twelve bits, then the bytes).
const BLOB_ID_SMALL_LIMIT: usize = 1 << 12;

/// What `SegmentReader.readString` throws over the record of the
/// external binary `blob_identifier`: `SegmentData.readLength` reads the
/// record's first eight bytes as a long (`MAX_MEDIUM_LENGTH_VALUE +
/// (readLong & 0x3fffffffffffffff)`, because the marker has its top two
/// bits set), which is never below `Integer.MAX_VALUE`.
///
/// Oak (and froe) writes an identifier of fewer than
/// `Segment.BLOB_ID_SMALL_LIMIT` (4096) bytes as a short blob-id record, whose first
/// eight bytes are the marker `0xE0 | length >> 8`, `length & 0xFF` and
/// the identifier's first six bytes. A record whose first eight bytes the
/// identifier does not determine — a long one (4096 bytes or more, whose
/// marker is followed by a record id), one under six bytes (the long reads
/// past it) or one froe could not decode as UTF-8 — no store Oak wrote
/// holds; it is refused as `R-query-store-unreadable`.
#[must_use]
pub fn read_string_error(blob_identifier: &str) -> QueryError {
    let bytes = blob_identifier.as_bytes();
    if bytes.len() < 6 || bytes.len() >= BLOB_ID_SMALL_LIMIT || blob_identifier.contains('\u{fffd}')
    {
        return QueryError::refused(
            STORE_UNREADABLE_RULE,
            format!(
                "the external binary {blob_identifier} is read as a string, whose record no \
                 store Oak wrote holds"
            ),
        );
    }
    let length = bytes.len();
    let mut head = [0_u8; 8];
    // `length` is under 4096 (checked above): the casts keep every bit.
    head[0] = 0xE0 | (length >> 8) as u8;
    head[1] = (length & 0xFF) as u8;
    head[2..].copy_from_slice(&bytes[..6]);
    let long = u64::from_be_bytes(head) & 0x3FFF_FFFF_FFFF_FFFF;
    QueryError::new(
        ILLEGAL_STATE,
        format!(
            "String is too long: {}; possibly trying to read a BLOB using getString; can not \
             convert BLOB to String",
            MAX_MEDIUM_LENGTH_VALUE + long
        ),
    )
}

/// The content of the external binary `blob_identifier`, as
/// `SegmentBlob.getNewStream` reads it through `DataStoreBlobStore`: an
/// in-memory `0x` identifier carries it; any other names a record of the
/// `FileDataStore` at `data_store`.
///
/// # Errors
///
/// `R-query-external-blob` when no data store is named, the identifier
/// names no record of one, or the record is not a file below the named
/// directory (it may be in an S3 or Azure blob store).
pub fn content(data_store: Option<&Path>, blob_identifier: &str) -> Result<Vec<u8>, QueryError> {
    let mut stream = open_content(data_store, blob_identifier)?;
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = stream.read_chunk(&mut buffer)?;
        if count == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
}

/// An external query binary read without materializing the whole record.
pub struct BlobStream<'identifier> {
    identifier: &'identifier str,
    source: Source<'identifier>,
}

enum Source<'identifier> {
    Record { path: PathBuf, file: File },
    Hex(&'identifier str),
}

/// Opens the same content as [`content`] for a caller that reads in chunks.
/// A file read failure remains a query refusal, even after earlier chunks.
pub fn open_content<'identifier>(
    data_store: Option<&Path>,
    blob_identifier: &'identifier str,
) -> Result<BlobStream<'identifier>, QueryError> {
    let source = if let Some(hex) = in_memory_hex(blob_identifier) {
        Source::Hex(hex)
    } else {
        let path = record(data_store, blob_identifier)?;
        let file = File::open(&path).map_err(|error| unreadable(blob_identifier, &path, &error))?;
        Source::Record { path, file }
    };
    Ok(BlobStream {
        identifier: blob_identifier,
        source,
    })
}

impl BlobStream<'_> {
    /// Reads into `buffer`, returning zero at EOF or for an empty buffer.
    pub fn read_chunk(&mut self, buffer: &mut [u8]) -> Result<usize, QueryError> {
        match &mut self.source {
            Source::Record { path, file } => loop {
                match file.read(buffer) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(unreadable(self.identifier, path, &error)),
                    Ok(count) => return Ok(count),
                }
            },
            Source::Hex(hex) => {
                let count = buffer.len().min(hex.len() / 2);
                for byte in &mut buffer[..count] {
                    *byte = u8::from_str_radix(&hex[..2], 16)
                        .map_err(|_| refused(self.identifier, "whose hex content is invalid"))?;
                    *hex = &hex[2..];
                }
                Ok(count)
            }
        }
    }
}

// Match the in-memory identifiers accepted by content_edit, borrowing
// even a long identifier rather than allocating its decoded contents.
fn in_memory_hex(identifier: &str) -> Option<&str> {
    let name = identifier
        .split_once('#')
        .map_or(identifier, |(name, _)| name);
    let hex = name.strip_prefix("0x")?;
    (hex.len().is_multiple_of(2)
        && (0..hex.len()).step_by(2).all(|at| {
            hex.get(at..at + 2)
                .is_some_and(|pair| u8::from_str_radix(pair, 16).is_ok())
        }))
    .then_some(hex)
}

fn unreadable(identifier: &str, path: &Path, error: &io::Error) -> QueryError {
    refused(
        identifier,
        &format!("whose record {} cannot be read: {error}", path.display()),
    )
}

/// `DataStoreBlobStore.getBlobLength`: the length `#<length>` carries
/// (`BlobId.of`, the text after the last `#`), an in-memory identifier's
/// byte count, else the record's length.
///
/// # Errors
///
/// As [`content`]; an identifier whose `#` suffix is no `long` (Oak's
/// `NumberFormatException`) or a negative one other than `-1`, which no
/// store Oak wrote holds, is refused as `R-query-store-unreadable`.
pub fn length(data_store: Option<&Path>, blob_identifier: &str) -> Result<u64, QueryError> {
    if let Some((_, suffix)) = blob_identifier.rsplit_once('#') {
        let invalid = || {
            QueryError::refused(
                STORE_UNREADABLE_RULE,
                format!("the external binary {blob_identifier} carries no valid length"),
            )
        };
        let parsed = crate::java_number::parse_long_str(suffix, 10).map_err(|_| invalid())?;
        // `-1` is `BlobId`'s "no length"; any other negative length no
        // store Oak wrote holds.
        if parsed != -1 {
            return u64::try_from(parsed).map_err(|_| invalid());
        }
    }
    if let Some(hex) = in_memory_hex(blob_identifier) {
        return Ok((hex.len() / 2) as u64);
    }
    let path = record(data_store, blob_identifier)?;
    std::fs::metadata(&path)
        .map(|metadata| metadata.len())
        .map_err(|error| unreadable(blob_identifier, &path, &error))
}

/// The record file of `blob_identifier` below the canonical `data_store`
/// root: `aa/bb/cc/<digest>` of the hex digest before any `#length`.
fn record(data_store: Option<&Path>, blob_identifier: &str) -> Result<PathBuf, QueryError> {
    let Some(data_store) = data_store else {
        return Err(refused(blob_identifier, "and no --data-store is named"));
    };
    let name = blob_identifier
        .split_once('#')
        .map_or(blob_identifier, |(name, _)| name);
    let digest = name
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && (name.len() == 40 || name.len() == 64);
    if !digest {
        return Err(refused(
            blob_identifier,
            "which names no FileDataStore record",
        ));
    }
    let root = std::fs::canonicalize(data_store).map_err(|error| {
        refused(
            blob_identifier,
            &format!(
                "and --data-store {} cannot be read: {error}",
                data_store.display()
            ),
        )
    })?;
    let path = root
        .join(&name[0..2])
        .join(&name[2..4])
        .join(&name[4..6])
        .join(name);
    let resolved = std::fs::canonicalize(&path).map_err(|_| {
        refused(
            blob_identifier,
            &format!(
                "whose record is not in the FileDataStore {}",
                root.display()
            ),
        )
    })?;
    if !resolved.starts_with(&root) || !resolved.is_file() {
        return Err(refused(
            blob_identifier,
            &format!(
                "whose record {} is not a file below the FileDataStore {}",
                path.display(),
                root.display()
            ),
        ));
    }
    Ok(resolved)
}

/// `R-query-external-blob` for `blob_identifier`, `detail` saying why.
fn refused(blob_identifier: &str, detail: &str) -> QueryError {
    QueryError::refused(
        QUERY_EXTERNAL_BLOB_RULE,
        format!(
            "the binary {blob_identifier} is held in an external blob store, {detail}; froe reads \
             a FileDataStore named with --data-store, never an S3 or Azure blob store"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probe's binary: 20000 bytes, its SHA-256 and `#20000`.
    const PROBED: &str = "024a11bc12d8709eed579a08725b40e62e958c70c085f7948132ca93df5760a8#20000";

    /// The pinned image's `Value.getString()` over the probed binary's
    /// record (`ext/property-getString`, `ext-column`, `ext-like`).
    #[test]
    fn a_string_read_throws_what_the_image_throws() {
        let error = read_string_error(PROBED);
        assert_eq!(
            error.to_string(),
            "java.lang.IllegalStateException: String is too long: 2325599249768739249; possibly \
             trying to read a BLOB using getString; can not convert BLOB to String"
        );
        assert_eq!(error.refusal, None);
        // The twelve-bit length reaches the marker's low nibble.
        let long_id = "a".repeat(300);
        let expected = MAX_MEDIUM_LENGTH_VALUE
            + (u64::from_be_bytes([0xE1, 0x2C, b'a', b'a', b'a', b'a', b'a', b'a'])
                & 0x3FFF_FFFF_FFFF_FFFF);
        assert!(
            read_string_error(&long_id)
                .message
                .lossy()
                .starts_with(&format!("String is too long: {expected};"))
        );
        for undetermined in ["abc", &"a".repeat(4096), "abcdef\u{fffd}"] {
            assert_eq!(
                read_string_error(undetermined).refusal,
                Some(STORE_UNREADABLE_RULE)
            );
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "froe-query-blob-store-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch");
        path
    }

    /// The content and length come from the named data store's record; no
    /// data store, or a record it does not hold, is refused.
    #[test]
    fn content_and_length_are_read_from_the_named_data_store() {
        let root = scratch("read");
        let digest = PROBED.split_once('#').expect("length").0;
        let directory = root
            .join(&digest[0..2])
            .join(&digest[2..4])
            .join(&digest[4..6]);
        std::fs::create_dir_all(&directory).expect("directory");
        std::fs::write(directory.join(digest), b"record bytes").expect("record");
        assert_eq!(content(Some(&root), PROBED), Ok(b"record bytes".to_vec()));
        // The length is the identifier's, not the record's.
        assert_eq!(length(Some(&root), PROBED), Ok(20000));
        assert_eq!(length(None, PROBED), Ok(20000));
        assert_eq!(length(Some(&root), digest), Ok(12));
        assert_eq!(content(None, "0x616263"), Ok(b"abc".to_vec()));
        assert_eq!(length(None, "0x616263"), Ok(3));
        let mut stream = open_content(None, "0x6162Ff#3").expect("hex identifier");
        let mut chunk = [0; 2];
        assert_eq!(stream.read_chunk(&mut chunk), Ok(2));
        assert_eq!(chunk, *b"ab");
        assert_eq!(stream.read_chunk(&mut chunk), Ok(1));
        assert_eq!(chunk[0], 0xff);
        assert_eq!(stream.read_chunk(&mut chunk), Ok(0));
        for (data_store, identifier) in [
            (None, PROBED),
            (
                Some(root.as_path()),
                "1111111111111111111111111111111111111111#3",
            ),
            (Some(root.as_path()), "not-a-digest"),
        ] {
            assert_eq!(
                content(data_store, identifier).map_err(|error| error.refusal),
                Err(Some(QUERY_EXTERNAL_BLOB_RULE))
            );
        }
        assert_eq!(
            length(Some(&root), "x#y").map_err(|error| error.refusal),
            Err(Some(STORE_UNREADABLE_RULE))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A record that is a symbolic link out of the data store is not read:
    /// the binary is refused as one in no data store froe was given.
    #[cfg(unix)]
    #[test]
    fn a_record_linked_outside_the_data_store_is_refused() {
        let root = scratch("linked");
        let outside = scratch("linked-outside");
        let digest = PROBED.split_once('#').expect("length").0;
        let directory = root
            .join(&digest[0..2])
            .join(&digest[2..4])
            .join(&digest[4..6]);
        std::fs::create_dir_all(&directory).expect("directory");
        let target = outside.join("record");
        std::fs::write(&target, b"outside bytes").expect("target");
        std::os::unix::fs::symlink(&target, directory.join(digest)).expect("link");
        assert_eq!(
            content(Some(&root), PROBED).map_err(|error| error.refusal),
            Err(Some(QUERY_EXTERNAL_BLOB_RULE))
        );
        assert_eq!(
            length(Some(&root), digest).map_err(|error| error.refusal),
            Err(Some(QUERY_EXTERNAL_BLOB_RULE))
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
