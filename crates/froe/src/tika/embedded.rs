//! Embedded documents, as a parser in the image hands them on, and the
//! entry point each of froe's leaf parsers offers on its own.
//!
//! Oak parses with a fresh `ParseContext`, so `AutoDetectParser.parse`
//! (tika-core 1.28.5) puts itself in the context as the `Parser` and a
//! `ParsingEmbeddedDocumentExtractor` as the `EmbeddedDocumentExtractor`.
//! An embedded document is therefore parsed by Oak's own `AutoDetectParser`
//! — `TypeDetector` alone, so by the `Content-Type` the container sets on
//! the embedded `Metadata`, `application/octet-stream` without one — into
//! `EmbeddedContentHandler(BodyContentHandler(handler))`.
//! `ParsingEmbeddedDocumentExtractor.parseEmbedded`:
//!
//! * with `outputHtml`, wraps the entry in `<div class="package-entry">`
//!   and writes a non-empty `resourceName` as an `h1` first;
//! * swallows the embedded parse's `TikaException` (an
//!   `EncryptedDocumentException` too) and propagates everything else
//!   (`CorruptedFileException` as an `IOException`).
//!
//! The embedded parse itself is `registry::parse_embedded_body`.

use super::registry;
use super::sink::{Document, Step};
use super::{ExtractionError, Metadata, Options};

/// `Metadata.RESOURCE_NAME_KEY`.
pub(crate) const RESOURCE_NAME: &str = "resourceName";

/// `ParsingEmbeddedDocumentExtractor.parseEmbedded(stream, handler,
/// metadata, outputHtml)` with `handler` the container's
/// `XHTMLContentHandler` (`document`), or a handler that passes to it.
///
/// `metadata` is the embedded document's: its `Content-Type`, if any,
/// chooses the parser, and it is changed as the embedded parse changes it.
pub(crate) fn parse_embedded(
    document: &mut Document<'_>,
    content: &[u8],
    metadata: &mut Metadata,
    output_html: bool,
    options: Options<'_>,
) -> Step {
    if output_html {
        document.start_with_class("div", Some("package-entry"))?;
        if let Some(name) = metadata.get(RESOURCE_NAME).filter(|name| !name.is_empty()) {
            let units: Vec<u16> = name.encode_utf16().collect();
            document.start("h1")?;
            document.characters(&units)?;
            document.end("h1")?;
        }
    }
    registry::parse_embedded_body(document, content, metadata, options)?;
    if output_html {
        document.end("div")?;
    }
    Ok(())
}

/// `AutoDetectParser.parse` over the configuration's composite and Oak's
/// `DefaultParser`, ending at the leaf parser `leaf_class`, whose `parse`
/// is `body`: what [`super::parse`] does for a type that leaf parser takes.
///
/// # Errors
///
/// As [`super::parse`].
pub(crate) fn parse_leaf(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
    leaf_class: &str,
    body: impl FnOnce(&[u8], &mut Document<'_>, Options<'_>) -> Step,
) -> Result<super::JavaString, ExtractionError> {
    metadata.set_name("Content-Type", media_type);
    if content.is_empty() {
        return Err(ExtractionError::failed(
            "ZeroByteFileException: InputStream must have > 0 bytes",
        ));
    }
    metadata.add_name("X-Parsed-By", "org.apache.tika.parser.CompositeParser");
    metadata.add_name("X-Parsed-By", "org.apache.tika.parser.DefaultParser");
    metadata.add_name("X-Parsed-By", "org.apache.tika.parser.DefaultParser");
    metadata.add_name("X-Parsed-By", leaf_class);
    let mut document = Document::new(metadata, options.write_limit);
    let outcome = body(content, &mut document, options);
    document.finish(outcome)
}
