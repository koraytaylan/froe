//! `Thumbnails/` and `Pictures/` entries: `handleZipEntry` hands each to
//! `EmbeddedDocumentUtil.parseEmbedded(stream, new
//! EmbeddedContentHandler(handler), metadata, false)` with `handler` the
//! parser's `XHTMLContentHandler` (behind the end-document shield).
//!
//! The embedded metadata holds the entry name as `resourceName` and the
//! entry's `embeddedResourceType`. A `Pictures/` entry's `Content-Type` is
//! what the image's default detector (`tika::mime`) gives it with that
//! name; a thumbnail has none. Oak's `AutoDetectParser` then parses it
//! ([`registry::parse_embedded_body`]).
//!
//! An entry whose data fails past the detector's prefix is only
//! reproduced where nothing reads it: the parser writes nothing, cannot
//! link, or is `TextAndCSVParser` throwing before it reads past the
//! prefix; the entry's failure then surfaces at the next entry.

use super::support::Entry;
use crate::tika::embedded::RESOURCE_NAME;
use crate::tika::metadata::Metadata;
use crate::tika::mime;
use crate::tika::registry::{self, LeafParser};
use crate::tika::sink::{Document, Halt, Step};
use crate::tika::{ExtractionError, Options};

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
    let (bytes, end) = entry.read_rest(DETECTOR_PREFIX, &mut |prefix| {
        let prefix = &prefix[..DETECTOR_PREFIX];
        if !is_picture {
            return reads_past_prefix(prefix, None);
        }
        mime::detect(prefix, Some(name), options.charsets).map_or(true, |media_type| {
            reads_past_prefix(prefix, Some(&media_type))
        })
    });
    if end.as_ref().is_err_and(Halt::is_refusal) {
        return end;
    }
    if end.is_err() && bytes.len() < DETECTOR_PREFIX && is_picture {
        // The detector's read of its prefix throws.
        return end;
    }
    let mut metadata = Metadata::new();
    metadata.set_name(RESOURCE_NAME, name);
    if name.starts_with("Thumbnails/") {
        metadata.set_name(EMBEDDED_RESOURCE_TYPE, "THUMBNAIL");
    }
    if is_picture {
        metadata.set_name(EMBEDDED_RESOURCE_TYPE, "INLINE");
        let prefix = &bytes[..bytes.len().min(DETECTOR_PREFIX)];
        let media_type =
            mime::detect(prefix, Some(name), options.charsets).map_err(Halt::unsupported)?;
        metadata.set_name("Content-Type", &media_type);
    }
    if end.is_err() {
        return failing_entry(&bytes, &metadata, end);
    }
    match registry::parse_embedded_body(document, &bytes, &mut metadata, options) {
        // `document.bytes_read` lags the position the container's
        // `SecureContentHandler` weighs the replayed text against.
        Err(Halt::Error(ExtractionError::Failed { reason })) if reason == "Zip bomb detected!" => {
            Err(Halt::unsupported(format!(
                "a picture's text meeting SecureContentHandler ({reason}) at a point froe does \
                 not know"
            )))
        }
        other => other,
    }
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

/// An entry whose data fails (`end`) after the detector's prefix.
fn failing_entry(bytes: &[u8], metadata: &Metadata, end: Step) -> Step {
    let media_type = metadata
        .get("Content-Type")
        .unwrap_or("application/octet-stream");
    if bytes.is_empty() {
        // `ZeroByteFileException`, swallowed; the next entry fails.
        return end;
    }
    match registry::composite_leaf_parser(media_type) {
        // Nothing reads the entry: the next `getNextEntry` closes it, and
        // its failure fails the parse.
        LeafParser::Empty | LeafParser::Absent(_) => end,
        LeafParser::Unlinked(_, missing) => Err(Halt::failed(format!(
            "NoClassDefFoundError: {}",
            missing.replace('.', "/")
        ))),
        LeafParser::TextAndCsv if registry::text_and_csv_finds_no_charset(bytes, metadata) => end,
        other => Err(Halt::unsupported(format!(
            "a picture whose entry fails while {} reads it",
            other.class_name()
        ))),
    }
}
