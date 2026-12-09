//! Tika 1.28.5's `ISArchiveParser` (`org.apache.tika.parser.isatab`):
//! ISA-Tab study files.
//!
//! `ISArchiveParser.parse` spools the input to a temporary file, looks for
//! a single investigation file (`i_*.txt`) beside it — in the JVM's
//! temporary directory, where Tika's own spool files are `apache-tika-*`,
//! so there is none — starts the XHTML document, writes the study heading
//! `h2` "STUDY " + the `Study Identifier` metadata value (`null` unless
//! the caller's metadata has one), and only then opens an
//! `AutoDetectReader` over the study with
//! `TikaConfig.getDefaultConfig().getEncodingDetector()`. Under `OSGi`
//! that default configuration is tika-core's own, whose service loader
//! sees no encoding detector (they live in the tika-parsers bundle): the
//! composite detector answers nothing for every input — an HTML
//! `<meta charset>` included, as the vectors show — and without a
//! `charset` parameter on the `Content-Type`, `AutoDetectReader` throws
//! `TikaException("Failed to detect the character encoding of a
//! document")`. Every parse therefore fails after the heading; the heading
//! matters only to a write limit that stops the parse first.

use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};

/// `ISArchiveParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.isatab.ISArchiveParser";

/// The text the image's Tika writes for an ISA-Tab study parsed as
/// `application/x-isatab`, with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] for every input the image parses (the
/// encoding detection fails after the study heading);
/// [`ExtractionError::Unsupported`] when the `Content-Type` carries a
/// `charset` parameter, which would decide the encoding instead.
pub fn parse_isatab(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(_content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    if super::mif::content_type_has_charset(document.metadata) {
        return Err(Halt::unsupported(
            "ISArchiveParser: a Content-Type charset parameter decides the encoding",
        ));
    }
    // `parseInvestigation` finds no `i_*.txt`; `parseStudy` writes the
    // heading (`element` skips only an empty value, and this one never is).
    let identifier = document
        .metadata
        .get("Study Identifier")
        .unwrap_or("null")
        .to_owned();
    let heading: Vec<u16> = format!("STUDY {identifier}").encode_utf16().collect();
    document.start("h2")?;
    document.characters(&heading)?;
    document.end("h2")?;
    Err(Halt::failed(
        "TikaException: Failed to detect the character encoding of a document",
    ))
}
