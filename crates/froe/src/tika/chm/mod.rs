//! Tika 1.28.5's `ChmParser` (`org.apache.tika.parser.chm`): Microsoft
//! Compiled HTML Help.
//!
//! In the image every parse throws before it writes a character:
//!
//! 1. `new ChmExtractor(stream)` reads the whole input and parses the ITSF
//!    and ITSP headers, the PMGL directory chunks, the LZXC control data
//!    and the reset table. A malformed file throws here (`TikaException`,
//!    `ChmParsingException`, an index or argument exception); a file whose
//!    first pass fails with an `IOException` is logged and the parse goes
//!    on with a half-built extractor.
//! 2. `xhtml.startDocument()` writes nothing (`XHTMLContentHandler` opens
//!    the head lazily).
//! 3. `EmbeddedDocumentUtil.tryToFindExistingLeafParser(HtmlParser.class,
//!    …)` finds no `HtmlParser` among Oak's parsers, so `ChmParser` calls
//!    `new HtmlParser()`, whose static initializer builds `TagSoup`'s
//!    `HTMLSchema`. `TagSoup` is absent from the image, so the parse throws
//!    `NoClassDefFoundError: org/ccil/cowan/tagsoup/Schema`, which
//!    `parsePage`'s `catch (IOException)` does not reach — before the
//!    first directory entry is decompressed, so the LZX decoder
//!    (`ChmLzxBlock`, `ChmLzxState`) never runs.
//!
//! Every step of the extractor's constructor is bounded by the input:
//! copies are checked against the array length before they allocate, the
//! reset table holds at most 5000 addresses, the KMP search for `LZXC` is
//! linear, each directory entry advances the cursor, and the PMGL chain
//! stops at the first block number it has seen (a block's successor is
//! read from the chunk at its offset, so the chain visits each distinct
//! chunk at most once). So the parse ends, and it ends in a throw, with an
//! empty handler: Oak indexes `TextExtractionError` for every CHM input.

use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};

/// `ChmParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.chm.ChmParser";

/// What the image's Tika does with a CHM file parsed as `media_type`
/// (`application/vnd.ms-htmlhelp`, `application/chm` or
/// `application/x-chm`): it throws, having written nothing.
///
/// # Errors
///
/// [`ExtractionError::Failed`] for every input: the extractor's own
/// exception for a malformed file, `NoClassDefFoundError` (`TagSoup`) for
/// every file it reads.
pub fn parse_chm(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(_content: &[u8], _document: &mut Document<'_>, _options: Options<'_>) -> Step {
    // Whether `ChmExtractor` throws or not, the next thing that can write is
    // past `new HtmlParser()`. `ChmParser` sets Content-Type to
    // `application/vnd.ms-htmlhelp` only after a successful construction,
    // and the next parse's `AutoDetectParser` replaces it.
    Err(Halt::failed(
        "ChmExtractor's exception, or NoClassDefFoundError: org/ccil/cowan/tagsoup/Schema \
         (new HtmlParser())",
    ))
}
