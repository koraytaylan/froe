//! `Thumbnails/` and `Pictures/` entries: `handleZipEntry` hands each to
//! `EmbeddedDocumentUtil.parseEmbedded(stream, new
//! EmbeddedContentHandler(handler), metadata, false)` with `handler` the
//! parser's `XHTMLContentHandler` (behind the end-document shield).
//!
//! The embedded metadata holds the entry name as `resourceName` and the
//! entry's `embeddedResourceType`. A `Pictures/` entry's `Content-Type` is
//! what the image's default detector (`tika::mime`) gives it with that
//! name; a thumbnail has none. Oak's `AutoDetectParser` then parses it
//! ([`registry::parse_embedded_entry`]).
//!
//! The entry's `TikaInputStream` pulls the zip stream's data in the reads
//! Java makes ([`Entry::read_as_tika_stream`]); the picture's parser reads
//! it as it delivered its data. Where the entry throws, the parser meets
//! the throw at its first read past the data, and the container fails at
//! the next entry unless the write limit or `SecureContentHandler` stopped
//! it first, on the text written before; each event is weighed against
//! the position beneath the zip stream once the reads serving it were
//! made.

use super::support::{Entry, TikaEntry};
use crate::tika::Options;
use crate::tika::embedded::RESOURCE_NAME;
use crate::tika::metadata::Metadata;
use crate::tika::mime;
use crate::tika::registry::{self, EntryStream, LeafParser};
use crate::tika::sink::{Document, Halt, InputEnd, Step};

/// `MimeTypes.getMinLength()`: the prefix the detector reads.
const DETECTOR_PREFIX: usize = 64 * 1024;

/// `TikaCoreProperties.EMBEDDED_RESOURCE_TYPE`.
const EMBEDDED_RESOURCE_TYPE: &str = "embeddedResourceType";

/// Parses the picture or thumbnail `name` from the rest of `entry`.
pub(super) fn parse_picture(
    name: &str,
    entry: &mut Entry<'_, '_>,
    document: &mut Document<'_>,
    options: Options<'_>,
) -> Step {
    let is_picture = name.contains("Pictures/");
    // Past the detector's prefix only a parser that reads on needs the
    // data; for the others the rest is inflated but not held, however
    // large it grows.
    let stream = entry.read_as_tika_stream(&mut |prefix| {
        let prefix = &prefix[..DETECTOR_PREFIX];
        if !is_picture {
            return reads_past_prefix(prefix, None);
        }
        mime::detect(prefix, Some(name), options.charsets).map_or(true, |media_type| {
            reads_past_prefix(prefix, Some(&media_type))
        })
    });
    let delivered = stream.reads.last().map_or(0, |&(delivered, _)| delivered);
    if stream.end.as_ref().is_err_and(Halt::is_refusal)
        || (stream.end.is_err() && delivered < DETECTOR_PREFIX as u64 && is_picture)
    {
        // Refusal (e.g., inflation limit) or the detector's prefix read threw.
        return stream.end;
    }
    let bytes = &stream.bytes;
    let mut metadata = Metadata::new();
    metadata.set_name(RESOURCE_NAME, name);
    if name.starts_with("Thumbnails/") {
        metadata.set_name(EMBEDDED_RESOURCE_TYPE, "THUMBNAIL");
    }
    if is_picture {
        metadata.set_name(EMBEDDED_RESOURCE_TYPE, "INLINE");
        let prefix = &bytes[..bytes.len().min(DETECTOR_PREFIX)];
        let media_type = mime::detect(prefix, Some(name), options.charsets).map_err(Halt::Error)?;
        metadata.set_name("Content-Type", &media_type);
    }
    if stream.end.is_err() {
        return failing_entry(document, &stream, &mut metadata, options);
    }
    // An entry ending within the detector's prefix met its `-1` there.
    let end = if stream.prefix_reads == stream.reads.len() {
        InputEnd::Ends
    } else {
        InputEnd::EntryEnds
    };
    let position = |consumed, past_end| stream.position(consumed, past_end);
    let entry_stream = EntryStream {
        end,
        position: &position,
        fills: &stream.fills,
        throws_again: stream.throws_again,
        lost: &stream.lost,
    };
    registry::parse_embedded_entry(document, bytes, &mut metadata, options, &entry_stream)
}

/// Whether the parser Oak's `AutoDetectParser` picks for an entry of
/// `media_type` (its `Content-Type`, none for a thumbnail) reads past the
/// first `prefix` bytes: not one that writes nothing, cannot link, or is
/// `TextAndCSVParser` finding no charset there.
fn reads_past_prefix(prefix: &[u8], media_type: Option<&str>) -> bool {
    let mut metadata = Metadata::new();
    if let Some(media_type) = media_type {
        metadata.set_name("Content-Type", media_type);
    }
    match registry::composite_leaf_parser(media_type.unwrap_or("application/octet-stream")) {
        LeafParser::Empty | LeafParser::Absent(_) | LeafParser::Unlinked(..) => false,
        LeafParser::TextAndCsv => !registry::text_and_csv_finds_no_charset(prefix, &metadata),
        _ => true,
    }
}

/// An entry whose data throws after the detector's prefix (a thumbnail's,
/// anywhere): what the parser makes of it before its read meets the throw,
/// then the throw again at the next `getNextEntry`.
fn failing_entry(
    document: &mut Document<'_>,
    stream: &TikaEntry,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Step {
    let end = stream.end.clone();
    let bytes = &stream.bytes;
    let media_type = metadata
        .get("Content-Type")
        .unwrap_or("application/octet-stream")
        .to_owned();
    if bytes.is_empty() {
        // `ZeroByteFileException`, swallowed; the next entry fails.
        return end;
    }
    match registry::composite_leaf_parser(&media_type) {
        // Nothing reads the entry: the next `getNextEntry` closes it, and
        // its failure fails the parse.
        LeafParser::Empty | LeafParser::Absent(_) => end,
        LeafParser::Unlinked(_, missing) => Err(Halt::failed(format!(
            "java.lang.NoClassDefFoundError: {}",
            missing.replace('.', "/")
        ))),
        LeafParser::TextAndCsv if registry::text_and_csv_finds_no_charset(bytes, metadata) => end,
        _ => {
            let position = |consumed, past_end| stream.position(consumed, past_end);
            let entry_stream = EntryStream {
                end: InputEnd::Throws,
                position: &position,
                fills: &stream.fills,
                throws_again: stream.throws_again,
                lost: &stream.lost,
            };
            registry::parse_embedded_entry(document, bytes, metadata, options, &entry_stream)?;
            end
        }
    }
}
