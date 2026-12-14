//! Tika 1.28.5's `ChmParser` (`org.apache.tika.parser.chm`): Microsoft
//! Compiled HTML Help.
//!
//! In the image every parse throws before it writes a character:
//!
//! 1. `new ChmExtractor(stream)` reads the whole input and parses the ITSF
//!    and ITSP headers, the PMGL directory chunks, the LZXC control data
//!    and the reset table (`extractor.rs`). A malformed file throws here
//!    (`TikaException`, `ChmParsingException`, or a `RuntimeException`
//!    `CompositeParser` wraps in a `TikaException`); a read that throws an
//!    `IOException` — a zip entry's — is logged and the parse goes on
//!    with a half-built extractor.
//! 2. `xhtml.startDocument()` writes nothing (`XHTMLContentHandler` opens
//!    the head lazily).
//! 3. `EmbeddedDocumentUtil.tryToFindExistingLeafParser(HtmlParser.class,
//!    …)` finds no `HtmlParser` among Oak's parsers, so `ChmParser` calls
//!    `new HtmlParser()`. `TagSoup` is absent from the image, so the parse
//!    throws `NoClassDefFoundError: org/ccil/cowan/tagsoup/Schema`, which
//!    `parsePage`'s `catch (IOException)` does not reach — before the
//!    first directory entry is decompressed, so the LZX decoder
//!    (`ChmLzxBlock`, `ChmLzxState`) never runs.
//!
//! So Oak indexes `TextExtractionError` for every CHM input. Which of the
//! two throws matters where the CHM is embedded (an ODF picture): no Tika
//! class catches the `NoClassDefFoundError`, an `Error`, so it fails the
//! container's parse, while the container swallows the extractor's
//! exception.
//!
//! Every step of the extractor's constructor is bounded by the input:
//! copies are checked against the array length before they allocate, the
//! reset table holds at most 5000 addresses, the search for `LZXC` is
//! linear, each directory entry advances the cursor, and the PMGL chain
//! stops at the first block number it has seen (a block's successor is
//! read from the chunk at its offset, so the chain visits each distinct
//! chunk at most once).

mod extractor;

use super::metadata::Metadata;
use super::sink::{Document, Halt, InputEnd, Step};
use super::{ExtractionError, Options};

/// `ChmParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.chm.ChmParser";

/// What `new HtmlParser()` throws in the image.
const NO_TAGSOUP: &str = "java.lang.NoClassDefFoundError: org/ccil/cowan/tagsoup/Schema";

/// What the image's Tika does with a CHM file parsed as `media_type`
/// (`application/vnd.ms-htmlhelp`, `application/chm` or
/// `application/x-chm`): it throws, having written nothing.
///
/// # Errors
///
/// [`ExtractionError::Failed`] for every input read by Tika's extractor or
/// failing in `HtmlParser`; [`ExtractionError::Undecidable`] if the
/// PMGL directory walk exceeds froe's heap cap.
pub fn parse_chm(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    // `IOUtils.toByteArray` reads to the end; a zip entry whose read
    // throws leaves the extractor half-built, its `IOException` caught.
    document.bytes_read = content.len() as u64;
    if document.input.end != InputEnd::Throws {
        extractor::construct(content).map_err(extractor::Thrown::into_halt)?;
    }
    document
        .metadata
        .set_name("Content-Type", "application/vnd.ms-htmlhelp");
    Err(Halt::failed(NO_TAGSOUP))
}
