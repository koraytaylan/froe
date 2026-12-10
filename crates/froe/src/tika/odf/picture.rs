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
//! An entry whose data fails past the detector's prefix fails the
//! container at the next entry, unless a parser reading it writes past
//! the write limit before its read meets the failure. froe weighs and
//! limits the picture's text as if the whole entry had been read, and
//! refuses where that is not decided per read (see
//! `reading_parser_meets_the_failure` and the zip-bomb bracket in
//! `parse_picture`).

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
        let media_type = mime::detect(prefix, Some(name), options.charsets).map_err(Halt::Error)?;
        metadata.set_name("Content-Type", &media_type);
    }
    if end.is_err() {
        return failing_entry(document, &bytes, &mut metadata, options, end);
    }
    // The picture's text reaches the container's `SecureContentHandler`
    // as the picture's parser reads the entry, while the position it is
    // weighed against moves between the entry's start (where
    // `document.bytes_read` stands) and the end of the entry, which the
    // zip stream has now read. Weighed against the start it can only fire
    // too early; weighed against the end, only too late.
    let end_position = entry.position().get();
    let mark = document.mark();
    let early = registry::parse_embedded_body(document, &bytes, &mut metadata.clone(), options);
    if !is_zip_bomb(&early) {
        return early;
    }
    document.rewind(mark);
    document.bytes_read = end_position;
    let late = registry::parse_embedded_body(document, &bytes, &mut metadata, options);
    if is_zip_bomb(&late) {
        return late;
    }
    Err(Halt::unsupported(
        "a picture's text meeting SecureContentHandler at a position between the entry's start \
         and end, which froe does not follow per read",
    ))
}

/// Whether `outcome` is `SecureContentHandler`'s.
fn is_zip_bomb(outcome: &Step) -> bool {
    matches!(
        outcome,
        Err(Halt::Error(ExtractionError::Failed { reason })) if reason == "Zip bomb detected!"
    )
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

/// An entry whose data fails (`end`) after the detector's prefix:
/// `bytes` is what the zip stream delivered before it failed.
fn failing_entry(
    document: &mut Document<'_>,
    bytes: &[u8],
    metadata: &mut Metadata,
    options: Options<'_>,
    end: Step,
) -> Step {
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
            "NoClassDefFoundError: {}",
            missing.replace('.', "/")
        ))),
        LeafParser::TextAndCsv if registry::text_and_csv_finds_no_charset(bytes, metadata) => end,
        other => reading_parser_meets_the_failure(document, bytes, metadata, options, other, end),
    }
}

/// A bound on the text `TextAndCSVParser` has not written when the read
/// that fails comes, from the delivered bytes not yet decoded or the
/// chars decoded but not yet handed on (at most one char per byte): the
/// entry's `TikaInputStream` buffer (64 KiB, as the detector's mark grew
/// it), the decoder's 8192 bytes, the reader's 8192 chars, the 20480
/// chars it hands on at once (the image's read log of a 150 022-byte
/// entry shows the text trailing the delivered bytes by up to 25 643),
/// and the closing events.
const TEXT_HELD_BACK: usize = 65536 + 8192 + 8192 + 20480 + 64;

/// A parser that reads the entry meets its failure: the zip stream hands
/// over every byte of the entry (`bytes`) and throws at the read after
/// the last, so the `IOException` reaches the parser there and fails the
/// container's parse — unless the container's write limit was reached by
/// the text written before that read, which Oak keeps.
///
/// With `T` the container's text when the parser writes everything it
/// makes of `bytes`, the text before the failure is a prefix of `T`:
/// - no write limit, or a limit `T` does not pass: the container fails;
/// - `TextAndCSVParser`, which writes as it reads and holds back less
///   than [`TEXT_HELD_BACK`] chars: a limit `T` passes by more than that
///   is reached first;
/// - another parser passing the limit, or a recording container (which
///   hands the picture's text on) the picture writes into, is refused.
fn reading_parser_meets_the_failure(
    document: &mut Document<'_>,
    bytes: &[u8],
    metadata: &mut Metadata,
    options: Options<'_>,
    parser: LeafParser,
    end: Step,
) -> Step {
    if !document.has_write_limit() && !document.is_recording() {
        return end;
    }
    let mark = document.mark();
    let limit = document.set_write_limit(None);
    let written = registry::parse_embedded_body(document, bytes, &mut metadata.clone(), options);
    let total = document.text_len();
    let wrote = document.wrote_since(&mark);
    document.rewind(mark);
    document.set_write_limit(limit);
    if let Err(halt) = written
        && halt.is_refusal()
    {
        return Err(halt);
    }
    if document.is_recording() {
        return if wrote {
            Err(Halt::unsupported(
                "a failing picture entry inside an embedded document, whose text before the \
                 failure froe does not follow per read",
            ))
        } else {
            end
        };
    }
    match limit {
        Some(limit) if total > limit => {
            if parser == LeafParser::TextAndCsv && total - TEXT_HELD_BACK > limit {
                registry::parse_embedded_body(document, bytes, metadata, options)
            } else {
                Err(Halt::unsupported(format!(
                    "a failing picture entry whose text before the failure may reach the write \
                     limit, which froe does not follow per read of {}",
                    parser.class_name()
                )))
            }
        }
        _ => end,
    }
}
