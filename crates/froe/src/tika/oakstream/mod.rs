//! The stream Oak hands Tika for a binary, as the parsers that look at it
//! see it.
//!
//! oak-search 1.90.0's `FulltextBinaryTextExtractor` parses
//! `new CountingInputStream(new LazyInputStream(blob::getNewStream))`; both
//! wrappers delegate every call, the stream supports `mark`/`reset`, so
//! Tika's `TikaInputStream.get` adds no buffer, and the parser reads the
//! blob's own stream through Tika's delegating proxies. What that stream
//! is depends on where the blob lives (oak-segment-tar 1.90.0
//! `SegmentBlob.getNewStream`, oak-blob-plugins 1.90.0
//! `DataStoreBlobStore.getInputStream`):
//!
//! * a value record in the segment store — a binary of under 16512 bytes
//!   (`MEDIUM_LIMIT`), and every binary of a repository without a data
//!   store below that — is a `SegmentStream` over the inline bytes, whose
//!   `available()` is what remains;
//! * a longer binary of a repository without a data store is a
//!   `SegmentStream` over a list of 4 KiB block records, whose
//!   `available()` is always 0;
//! * a data-store binary (16512 bytes or more when the repository has one)
//!   is a `ByteArrayInputStream` (in-memory and cached records) or the
//!   record's stream in a `BufferedInputStream` (a `FileDataStore` file):
//!   `available()` is what remains.
//!
//! In every case a `read(b, off, len)` returns `min(len, remaining)` bytes,
//! `skip` skips what it is asked up to the end, and `mark`/`reset` work: of
//! the stream's behaviour only `available()` differs, and only
//! `IptcAnpaParser` (`getSection`) and ASM's `ClassReader.readStream` (the
//! class parser's buffer) ask for it. Verified in the image's Sling, whose
//! repository has no data store: every binary is a `SegmentStream`,
//! `available()` the remaining bytes below 16512 and 0 from there.

/// What `available()` answers on the stream a parser reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlobStream {
    /// The bytes that remain: an inline segment value or a data-store
    /// record (and a `ByteArrayInputStream`).
    Remaining,
    /// Always 0: a segment binary stored as a list of block records.
    BlockList,
}

impl BlobStream {
    /// `Segment.MEDIUM_LIMIT`: the shortest binary the segment writer
    /// stores as a block list (or hands to the data store).
    pub const MEDIUM_LIMIT: u64 = 16_512;

    /// The stream of a binary of `length` bytes in a segment store without
    /// a data store — the default the parsers assume.
    #[must_use]
    pub const fn segment(length: u64) -> Self {
        if length < Self::MEDIUM_LIMIT {
            Self::Remaining
        } else {
            Self::BlockList
        }
    }

    /// The stream of a binary of `length` bytes in a repository whose data
    /// store takes the binaries the segment store does not inline.
    #[must_use]
    pub const fn with_data_store(_length: u64) -> Self {
        Self::Remaining
    }

    /// `available()` with `remaining` bytes left.
    pub(crate) const fn available(self, remaining: usize) -> usize {
        match self {
            Self::Remaining => remaining,
            Self::BlockList => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BlobStream;

    #[test]
    fn the_segment_store_inlines_below_the_medium_limit() {
        assert_eq!(BlobStream::segment(0), BlobStream::Remaining);
        assert_eq!(BlobStream::segment(16_511), BlobStream::Remaining);
        assert_eq!(BlobStream::segment(16_512), BlobStream::BlockList);
        assert_eq!(BlobStream::with_data_store(1 << 20), BlobStream::Remaining);
        assert_eq!(BlobStream::BlockList.available(10), 0);
        assert_eq!(BlobStream::Remaining.available(10), 10);
    }
}
