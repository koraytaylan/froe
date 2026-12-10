//! `PDFBox` 2.0.35's `org.apache.pdfbox.pdfparser` as Tika 1.28.5's
//! `PDFParser` runs it: `PDDocument.load(stream, "", memoryUsageSetting)`,
//! a lenient `PDFParser` over the whole input (`ScratchFileBuffer`), and
//! `PDFStreamParser` for content streams.
//!
//! [`load`] reproduces `PDFParser.parse()`: the header (`%PDF-x.y`, else
//! `%FDF-x.y`, garbage before it skipped), `startxref`, the `/Prev` chain of
//! xref tables and streams (hybrid `/XRefStm` included), the checks and
//! brute-force repairs of offsets, the trailer rebuilt from a scan when the
//! xref is unusable, decryption with the empty password, and the initial
//! parse of every object reachable from the trailer, the catalog and the
//! info dictionary. `PDFBox` 2.0 parses all of them at load time and has no
//! lazy loading afterwards: an object it did not reach stays out of
//! [`LoadedDocument::objects`] (and resolves to `null`), and an object that
//! fails to parse fails the load (as `PDFBox` does), so no entry is an
//! error.
//!
//! `PDDocument.getVersion()` (not used by Tika, which reads the header
//! version `COSDocument.getVersion()`) needs the header version and the
//! catalog's `/Version` name: `max(Float.parseFloat(version), header)` when
//! the header version is at least 1.4. Both are in [`LoadedDocument`].
//!
//! Repairs follow `PDFBox` exactly, `java.util.HashMap` iteration order
//! included ([`crate::java_hash`]). The load answers
//! [`PdfError::Undecidable`](crate::tika::pdf::cos::PdfError::Undecidable)
//! only where the JVM rather than `PDFBox` decides: a page tree nested
//! deeper than its stack, and an xref stream with more rows than are
//! iterated.

mod content;
mod document;
mod dynamic;
#[cfg(test)]
mod fixtures;
mod lexer;
mod number;
mod objects;
mod pages;
mod rebuild;
mod repair;
mod resolver;
mod source;
mod stream;
#[cfg(test)]
mod tests;
mod traverse;
mod xref;

/// `HashMap<K, V>`, its parameters in Java's order, iterating as the
/// image's JDK does.
pub(crate) type KeyedHashMap<K, V> = crate::java_hash::JavaHashMap<V, K>;

pub(crate) use content::{ContentParser, ContentToken};

use crate::tika::pdf::cos::{Dictionary, Objects, PdfResult};
use crate::tika::pdf::crypt::SecurityHandler;

/// What `PDDocument.load` leaves for Tika.
#[derive(Debug)]
pub(crate) struct LoadedDocument {
    /// The object pool: every object the parse reached, by key.
    pub(crate) objects: Objects,
    /// `COSDocument.getTrailer()`.
    pub(crate) trailer: Dictionary,
    /// The header version (`%PDF-x.y` / `%FDF-x.y`), as `COSDocument`
    /// holds it (1.4 when there is no header, 1.7 when its version does not
    /// parse).
    pub(crate) header_version: f32,
    /// Present when the trailer has `/Encrypt` and decryption succeeded.
    pub(crate) security: Option<SecurityHandler>,
}

/// `parseCOSString()` of a `COSParser` over `bytes` with no document, as
/// Tika's `PDFEncodedStringDecoder` runs it: the string object at the
/// start of `bytes`.
pub(crate) fn parse_string(bytes: &[u8]) -> PdfResult<crate::tika::pdf::cos::Object> {
    lexer::Lexer::new(source::RandomAccessSource::new(bytes), false, false).parse_cos_string()
}

/// `PDDocument.load(bytes, "")` as Tika calls it.
pub(crate) fn load(bytes: &[u8]) -> PdfResult<LoadedDocument> {
    let mut parser = document::CosParser::new(bytes);
    parser.parse()?;
    Ok(LoadedDocument {
        objects: parser.pool,
        trailer: parser.trailer.unwrap_or_default(),
        header_version: parser.header_version,
        security: parser.security,
    })
}
