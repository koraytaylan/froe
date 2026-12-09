//! Tika 1.28.5's `ImageParser` (`org.apache.tika.parser.image`) as the image
//! runs it for `image/x-jbig2`, the one type of `ImageParser` the image's
//! Tika does not hand to the configuration's `EmptyParser`.
//!
//! `ImageParser.parse` asks `ImageIO.getImageReadersByMIMEType` for a reader
//! of the `Content-Type`. The image's JDK 21.0.10 registers only its own
//! `ImageReaderSpi`s (BMP, GIF, JPEG, PNG, TIFF, WBMP — no bundle or jar in
//! the image adds a `META-INF/services/javax.imageio.spi.ImageReaderSpi`),
//! and none of them claims `image/x-jbig2`, so no reader runs and the bytes
//! are never read. The `setIfPresent` translations then find none of the
//! `ImageIO` names in the metadata, and the parser writes an empty XHTML
//! document: the head alone, one newline per metadata value already
//! present.

use super::metadata::Metadata;
use super::sink::{Document, Step};
use super::{ExtractionError, Options};

/// `ImageParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.image.ImageParser";

/// The `ImageIO` names `ImageParser.setIfPresent` translates.
const TRANSLATED: [&str; 3] = [
    "CommentExtensions CommentExtension",
    "markerSequence com",
    "Data BitsPerSample",
];

/// The text the image's Tika writes for a binary parsed as `media_type`
/// (`image/x-jbig2`), with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] for an empty binary, which Tika rejects
/// before any parser runs; [`ExtractionError::Unsupported`] when an earlier
/// parse left one of the `ImageIO` names `ImageParser` translates in the
/// metadata.
pub fn parse_jbig2(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(_content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    // `getImageReadersByMIMEType` finds no reader for the type; only a value
    // an earlier parse left under an `ImageIO` name would be translated.
    if TRANSLATED
        .iter()
        .any(|name| document.metadata.get(name).is_some())
    {
        return Err(super::sink::Halt::unsupported(
            "ImageParser translates an ImageIO metadata name an earlier parse left",
        ));
    }
    document.end_document()
}
