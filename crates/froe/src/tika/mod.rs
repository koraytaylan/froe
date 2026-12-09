//! The text the pinned image's Tika hands Oak for a binary.
//!
//! Oak 1.90.0 (`oak-search` `FulltextBinaryTextExtractor.parseStringValue0`)
//! parses a binary with an `AutoDetectParser` over its own
//! `tika-config.xml` into a `WriteOutContentHandler` limited to
//! `maxExtractLength`, and indexes `handler.toString()` — or
//! `TextExtractionError` when the parse throws anything but the write limit.
//! The image (apache/sling:14) runs Tika 1.28.5 with `PDFBox` 2.0.35; the
//! detector is `TypeDetector` alone, so the parser is chosen by the
//! `Content-Type` Oak sets and nothing is sniffed.
//!
//! [`parse`] reproduces that string. What a parser writes is not the bare
//! document text: Tika's `XHTMLContentHandler` wraps it in an XHTML
//! document whose formatting newlines the handler also records — one per
//! metadata value present when the body starts, the document title, a
//! newline after each block element — and its `SafeContentHandler`
//! replaces characters XML cannot carry. The `sink` module models that chain
//! (`XHTMLContentHandler` → `SecureContentHandler` → `WriteOutContentHandler`).
//!
//! Oak reuses one `Metadata` for every value of a multi-valued binary
//! property, so a parse sees what the previous value's parse left there;
//! [`Metadata`] is the caller's, and [`parse`] changes it exactly as Tika
//! does.
//!
//! Where a parser's output depends on a part froe has not ported, [`parse`]
//! answers [`ExtractionError::Unsupported`] instead of guessing: froe never
//! indexes text Oak would not.

pub mod afm;
pub mod anpa;
pub mod applefile;
pub mod audio;
pub mod charsets;
pub mod chm;
pub mod class;
pub mod dbf;
pub mod dcxml;
pub(crate) mod detect;
pub mod dif;
pub(crate) mod embedded;
pub mod fictionbook;
pub mod flatodf;
pub mod flv;
pub(crate) mod htmlcharset;
pub mod idml;
pub mod isatab;
pub(crate) mod javanum;
pub(crate) mod javatime;
pub mod jbig2;
pub(crate) mod jlang;
pub mod mbox;
pub mod metadata;
pub mod midi;
pub mod mif;
pub mod mime;
pub mod mp3;
pub mod msowner;
pub mod oakstream;
pub mod odf;
pub mod onenote;
pub(crate) mod pdf;
pub mod registry;
pub mod rtf;
pub(crate) mod sink;
pub mod spreadsheetml;
#[cfg(test)]
pub(crate) mod test_fixtures;
pub mod ttf;
pub mod wordml;
pub mod wordperfect;
pub mod xliff;
pub mod xlz;
pub mod xml;
pub mod zip;

pub use charsets::JavaCharsets;
pub use metadata::Metadata;

/// Why [`parse`] produced no text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtractionError {
    /// The parse throws in the image: Oak indexes `TextExtractionError`.
    Failed {
        /// What throws, for diagnostics.
        reason: String,
    },
    /// froe does not reproduce this parse; the caller must refuse.
    Unsupported {
        /// The parser and the part of its behaviour froe lacks.
        reason: String,
    },
}

impl ExtractionError {
    /// A failure the image's parse meets.
    pub(crate) fn failed(reason: impl Into<String>) -> Self {
        Self::Failed {
            reason: reason.into(),
        }
    }

    /// A parse froe does not reproduce.
    pub(crate) fn unsupported(reason: impl Into<String>) -> Self {
        Self::Unsupported {
            reason: reason.into(),
        }
    }
}

/// How one parse is run: the parts of Oak's setup that are not the binary.
#[derive(Clone, Copy)]
pub struct Options<'a> {
    /// `WriteOutContentHandler`'s limit in UTF-16 code units — Oak's
    /// `IndexDefinition.getMaxExtractLength()`; `None` for its `-1`.
    pub write_limit: Option<usize>,
    /// The JDK's charsets, for parsers that decode bytes by name.
    pub charsets: &'a dyn JavaCharsets,
}

/// The text the image's Tika writes for `content`, parsed as
/// `media_type` — the (mapped) `jcr:mimeType` Oak sets as `Content-Type`,
/// already one of the types [`registry::leaf_parser`] knows.
///
/// `metadata` is Oak's `Metadata` for the property: it carries
/// `Content-Encoding` when Oak set it, and whatever an earlier value's parse
/// left; it is changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (Oak indexes
/// `TextExtractionError`), [`ExtractionError::Unsupported`] when froe does
/// not reproduce the parse.
pub fn parse(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    // `AutoDetectParser.parse`: the detected type replaces Content-Type,
    // and an empty stream throws `ZeroByteFileException` before any parser.
    metadata.set_name("Content-Type", media_type);
    if content.is_empty() {
        return Err(ExtractionError::failed(
            "ZeroByteFileException: InputStream must have > 0 bytes",
        ));
    }
    let Some(parser) = registry::leaf_parser(media_type) else {
        return Err(ExtractionError::unsupported(format!(
            "{media_type} is not a type the image's Tika parses"
        )));
    };
    // `CompositeParser.parse` records each level it passes: the
    // configuration's composite, then — for every parser but the
    // configuration's own `EmptyParser` — Oak's `DefaultParser`, which under
    // `OSGi` holds the `DefaultParser` tika-parsers' bundle activator
    // registers as a service, and finally the leaf.
    metadata.add_name("X-Parsed-By", "org.apache.tika.parser.CompositeParser");
    let leaf_class = parser.class_name();
    if leaf_class != "org.apache.tika.parser.EmptyParser" {
        metadata.add_name("X-Parsed-By", "org.apache.tika.parser.DefaultParser");
        metadata.add_name("X-Parsed-By", "org.apache.tika.parser.DefaultParser");
    }
    metadata.add_name("X-Parsed-By", leaf_class);
    let mut document = sink::Document::new(metadata, options.write_limit);
    let outcome = registry::run(parser, content, &mut document, options);
    document.finish(outcome)
}
