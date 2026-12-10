//! Writing a Lucene index directory into the repository.
//!
//! `docs/analysis/index-lucene-storage.md` §1–§3 specify the shape: a
//! directory node carrying `dirListing`, one child per file carrying
//! `uniqueKey`, `blobSize`, `jcr:lastModified` and `jcr:data`.
//!
//! **The single-blob encoding, and only that one.** §3.4 says which writer
//! produces which: Oak's buffered directory writes one binary per chunk,
//! and its single-blob form writes the file as one binary with the key
//! appended once. froe writes the single-blob form because that is what the
//! consumer build produces by default — `oak.lucene.enableSingleBlobIndexFiles`
//! defaults to true. The buffered form is *read* and never written, which is
//! a departure from the oak-run importer froe replaces, recorded here: it is
//! why plan 0008's round-trip comparison is against the reader's view of the
//! files rather than against the blobs.
//!
//! **`dirListing` in Oak's order.** Oak stores it in the iteration order of
//! the directory's JDK 21 concurrent hash set, which depends on the set's
//! history; `listing` replays it and a caller hands the order over
//! (`OakDirectoryWriter::with_listing_order`). A writer given none lists
//! its files by name.
//!
//! **Through the data store, when one is named.** With a
//! `GarbageCollectableBlobStore` bound, Oak's Lucene provider hands its
//! directories `BlobFactory.getBlobStoreBlobFactory`, so every file — at
//! any size, not only from the segment writer's 16 512 bytes — is
//! `DataStoreBlobStore.writeBlob(…, SYNCHRONOUS)`: an in-memory `0x` id up
//! to the minimum record length, a `<sha-256>#<length>` record above it
//! (`docs/analysis/index-lucene-storage.md` §4).
//! `OakDirectoryWriter::with_data_store` does the same and keeps each id
//! for the blob-id tracker.
//!
//! **No `unsafeForActiveDeletion`.** Oak sets it only while the active
//! deleted-blob collector's flag is up — an `MBean` operation on the running
//! JVM, with nothing of it in the store until it marks the current files.
//! froe writes files as the flag's JVM-start default leaves them; a
//! content edit refuses a commit whose store shows the flag was ever set
//! (`R-lucene-active-deletion`).

pub(crate) mod listing;

use std::collections::BTreeMap;
use std::io::Read;

use crate::checksum::Crc32;
use crate::writer::content_edit::DataStore;

use crate::content::property::PropertyType;
use crate::error::{Error, Result};
use crate::index::lucene::directory::{
    BLOB_SIZE_PROPERTY, DIRECTORY_LISTING_PROPERTY, UNIQUE_KEY_PROPERTY, UNIQUE_KEY_SIZE,
};
use crate::segment::record::RecordIdentifier;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter, SegmentSink,
};

/// `OakDirectory`'s own default, and what a definition without an explicit
/// `blobSize` gets.
pub const DEFAULT_BLOB_SIZE: i64 = 1_048_576 - 4096;

/// Whether the directory node carries `dirListing`.
///
/// Oak writes it under `saveDirectoryListing`, which defaults to true; a
/// definition that turned it off is one whose listing must be derived from
/// the child nodes instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DirectoryListing {
    /// Write `dirListing`.
    Saved,
    /// Write none.
    Omitted,
}

/// Builds a `:data`-shaped subtree, one file at a time.
pub struct OakDirectoryWriter<'writer, Sink: SegmentSink> {
    writer: &'writer mut RecordWriter<Sink>,
    blob_size: i64,
    listing: DirectoryListing,
    /// The written children, by name.
    files: BTreeMap<String, RecordIdentifier>,
    /// The listing's order, when the caller replayed Oak's; name order
    /// otherwise.
    listing_order: Option<Vec<String>>,
    /// The data store files go to, when one is named.
    data_store: Option<DataStore>,
    /// What went to the data store, in write order.
    blobs: Vec<DirectoryBlob>,
}

/// One file the directory wrote through the data store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryBlob {
    /// The file's name.
    pub name: String,
    /// The id `DataStoreBlobStore.writeBlob` returned: an in-memory `0x` id
    /// or a record's `<sha-256>#<length>`.
    pub identifier: String,
    /// The stored length: the file and its sixteen key bytes.
    pub length: u64,
    /// The CRC32 of those bytes.
    pub crc32: u32,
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

impl<'writer, Sink: SegmentSink> OakDirectoryWriter<'writer, Sink> {
    /// Starts a directory whose files are chunked at `blob_size`.
    pub fn new(
        writer: &'writer mut RecordWriter<Sink>,
        blob_size: i64,
        listing: DirectoryListing,
    ) -> Self {
        Self {
            writer,
            blob_size,
            listing,
            files: BTreeMap::new(),
            listing_order: None,
            data_store: None,
            blobs: Vec::new(),
        }
    }

    /// Writes `dirListing` in `order` — Oak's, as [`listing`] replays it —
    /// which must name exactly the directory's files; any other order
    /// falls back to name order.
    #[must_use]
    pub(crate) fn with_listing_order(mut self, order: Vec<String>) -> Self {
        self.listing_order = Some(order);
        self
    }

    /// Writes every file into `data_store` (none: into segments), as the
    /// Lucene provider's `BlobStoreBlobFactory` does.
    #[must_use]
    pub(crate) fn with_data_store(mut self, data_store: Option<&DataStore>) -> Self {
        self.data_store = data_store.cloned();
        self
    }

    /// What went to the data store so far, in write order.
    pub(crate) fn take_blobs(&mut self) -> Vec<DirectoryBlob> {
        std::mem::take(&mut self.blobs)
    }

    /// One file's stored bytes as a binary value: a segment value record,
    /// or `DataStoreBlobStore.writeBlob`'s id at any length.
    fn write_content(&mut self, name: &str, content: impl Read) -> Result<RecordIdentifier> {
        let Some(data_store) = &self.data_store else {
            return self.writer.write_binary_stream(content);
        };
        let mut measured = Measured {
            inner: content,
            length: 0,
            checksum: Crc32::new(),
        };
        let mut prefix = Vec::new();
        (&mut measured)
            .take(data_store.prefix_length())
            .read_to_end(&mut prefix)?;
        let identifier = data_store.identifier(&prefix, &mut measured)?;
        let record = self.writer.write_external_binary_identifier(&identifier)?;
        self.blobs.push(DirectoryBlob {
            name: name.to_owned(),
            identifier,
            length: measured.length,
            crc32: measured.checksum.finish(),
        });
        Ok(record)
    }

    /// Adds one file, streaming it.
    ///
    /// The file's bytes and then sixteen key bytes go into a single binary,
    /// which is the single-blob encoding of §3.1. The key is appended
    /// **once**, after the whole file — not per chunk, which is what the
    /// buffered form does.
    pub fn add_file(&mut self, name: &str, reader: impl Read) -> Result<()> {
        let mut key = [0u8; UNIQUE_KEY_SIZE as usize];
        crate::writer::identifier_generator::random_bytes(&mut key)?;
        self.add_file_drawn(name, reader, key, epoch_milliseconds())
    }

    /// [`Self::add_file`] with the values `OakDirectory` draws given: the
    /// `uniqueKey` bytes from its `SecureRandom`, and `jcr:lastModified`
    /// from `System.currentTimeMillis()` — so a content edit's plan, its
    /// apply and a replay write one directory.
    pub(crate) fn add_file_drawn(
        &mut self,
        name: &str,
        reader: impl Read,
        key: [u8; UNIQUE_KEY_SIZE as usize],
        last_modified: i64,
    ) -> Result<()> {
        if self.files.contains_key(name) {
            return Err(Error::InvalidFormat {
                details: format!(
                    "the index directory already holds a file named {name}; a directory \
                     with two files of one name is not one Oak can read"
                ),
            });
        }

        let mut key_text = String::with_capacity(key.len() * 2);
        for byte in &key {
            use std::fmt::Write as _;
            let _ = write!(key_text, "{byte:02x}");
        }

        // The file, then the key: `Read::chain` keeps this streaming, so a
        // file of any size costs one block of memory rather than its length.
        let value = self.write_content(name, reader.chain(&key[..]))?;

        let properties = vec![
            PropertyToWrite {
                name: UNIQUE_KEY_PROPERTY.to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(self.writer.write_string(&key_text)?),
            },
            PropertyToWrite {
                name: BLOB_SIZE_PROPERTY.to_owned(),
                property_type: PropertyType::Long,
                values: PropertyValuesToWrite::Single(
                    self.writer.write_string(&self.blob_size.to_string())?,
                ),
            },
            PropertyToWrite {
                name: "jcr:lastModified".to_owned(),
                property_type: PropertyType::Long,
                values: PropertyValuesToWrite::Single(
                    self.writer.write_string(&last_modified.to_string())?,
                ),
            },
            PropertyToWrite {
                name: "jcr:data".to_owned(),
                property_type: PropertyType::Binary,
                values: PropertyValuesToWrite::Single(value),
            },
        ];
        let node = self
            .writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &properties)?;
        self.files.insert(name.to_owned(), node);
        Ok(())
    }

    /// Keeps a file an earlier commit wrote, its node as it was: what
    /// `OakDirectory` leaves of a file no writer touched.
    pub fn keep_file(&mut self, name: &str, node: RecordIdentifier) {
        self.files.insert(name.to_owned(), node);
    }

    /// Finishes the directory node.
    pub fn finish(self) -> Result<RecordIdentifier> {
        let children: Vec<(String, RecordIdentifier)> = self
            .files
            .iter()
            .map(|(name, record)| (name.clone(), *record))
            .collect();

        let mut properties = Vec::new();
        if self.listing == DirectoryListing::Saved {
            let ordered = self.listing_order.as_ref().filter(|order| {
                order.len() == self.files.len()
                    && order.iter().all(|name| self.files.contains_key(name))
            });
            debug_assert!(
                self.listing_order.is_none() || ordered.is_some(),
                "the listing order names other files than the directory's"
            );
            let in_order: Vec<&String> = match ordered {
                Some(order) => order.iter().collect(),
                None => self.files.keys().collect(),
            };
            let names: Vec<RecordIdentifier> = in_order
                .into_iter()
                .map(|name| self.writer.write_string(name))
                .collect::<Result<_>>()?;
            properties.push(PropertyToWrite {
                name: DIRECTORY_LISTING_PROPERTY.to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Multiple(names),
            });
        }

        self.writer.write_node(
            None,
            &[],
            &match children.as_slice() {
                [] => ChildNodesToWrite::Zero,
                [(name, node)] => ChildNodesToWrite::One {
                    name: name.clone(),
                    node: *node,
                },
                many => ChildNodesToWrite::Many(many.to_vec()),
            },
            &properties,
        )
    }
}

/// Now, in epoch milliseconds.
fn epoch_milliseconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(0))
}

/// `R-external-blob-store` for the offline commands, which take no data
/// store: in a store whose archives reference external binaries — the mark
/// of a deployment with a blob store — Oak's Lucene provider writes every
/// index file through `BlobStoreBlobFactory` into that blob store
/// (`index-lucene-storage.md` §4), so froe does not write `what` into
/// segments instead.
pub(crate) fn refuse_in_external_blob_store(
    repository: &crate::store::Repository,
    what: &str,
) -> Result<()> {
    if crate::writer::content_edit::uses_external_blob_store(repository.archives()) {
        return Err(Error::IndexingStopped {
            rule: Some("R-external-blob-store"),
            exception: None,
            details: format!(
                "R-external-blob-store: {what}: the store keeps binaries in an external blob \
                 store, where Oak writes every Lucene index file (BlobStoreBlobFactory); the \
                 offline index commands take no data store, so froe does not write the files \
                 into segments instead"
            ),
        });
    }
    Ok(())
}
