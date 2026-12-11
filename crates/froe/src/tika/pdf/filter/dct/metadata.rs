//! The JPEG reader's Java metadata parser (`javax_imageio_jpeg_image_1.0`
//! and `javax_imageio_jpeg_stream_1.0`) as far as `DCTFilter` observes it:
//! whether parsing throws and what, the first `SOF`'s component count
//! (the standard tree's `NumChannels`), and the `app14Adobe` transform of
//! the native tree, whose construction validates the Huffman tables and
//! the JFIF ICC profile.
//!
//! Written clean-room from `docs/clean-room/spec-java-imageio-jpeg.md`
//! §2.6, the public "JPEG Metadata Format Specification and Usage Notes",
//! ITU T.81, JFIF 1.02, Adobe TN 5116 and black-box probes of the pinned
//! image through public API (`tests/fixtures/clean-room/
//! wp15-imageio-jpeg/`); no JDK or prior-port source consulted.
//!
//! The parser reads through a 4096-byte window over the stream. It reads
//! the fields of a segment from the window as it needs them, without
//! bounding them by the segment's declared length, and then counts the
//! declared length as consumed; so a length that disagrees with the
//! contents shifts where the next marker is looked for, onto whatever the
//! window holds, and a read past the window throws as Java's array
//! accesses do ([`window`]).

mod segments;
mod window;

use super::Thrown;
use super::stream::ImageStream;
pub(super) use segments::Metadata;

/// Parses image metadata from the stream's position.
pub(super) fn parse_image(stream: &mut ImageStream<'_>) -> Result<Metadata, Thrown> {
    segments::parse(stream, false, false)
}

/// Parses stream metadata (a tables-only datastream) from the stream's
/// position.
pub(super) fn parse_stream(stream: &mut ImageStream<'_>) -> Result<(), Thrown> {
    segments::parse(stream, true, false).map(drop)
}
