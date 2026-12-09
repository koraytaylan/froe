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
    let (bytes, end) = entry.read_rest();
    if let Err(Halt::Error(ExtractionError::Unsupported { .. })) = end {
        return end;
    }
    let is_picture = name.contains("Pictures/");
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
        LeafParser::Other(registry::TEXT_AND_CSV)
            if matches!(
                registry::text_and_csv(bytes, metadata),
                Err(Halt::Error(ExtractionError::Failed { .. }))
            ) =>
        {
            end
        }
        other => Err(Halt::unsupported(format!(
            "a picture whose entry fails while {} reads it",
            other.class_name()
        ))),
    }
}
