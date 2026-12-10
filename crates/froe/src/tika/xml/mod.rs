//! The image's XML parsing for Tika: `XMLReaderUtils.parseSAX` (tika-core
//! 1.28.5) over JDK 21.0.10's internal Xerces
//! (`com.sun.org.apache.xerces.internal`), as the SAX events a
//! `ContentHandler` receives — in the image's order and chunking, and up to
//! exactly where a malformed document throws.
//!
//! The port follows the Java classes method by method, so the buffer
//! arithmetic that decides where character data is split stays the same:
//! `XMLEntityScanner` (`scanner`), `XMLEntityManager` and the readers
//! (`entity`, `input`, with Xerces' encoding names in `encodings`, and
//! `InputStreamReader` over `crate::java_charset` in `decoder`), the
//! document scanners (`document`, `markup`), start and end tags
//! (`element`), the internal DTD subset (`dtd`) and the
//! `XMLNSDTDValidator` / `AbstractSAXParser` end of the pipeline
//! (`pipeline`). XML 1.1 documents switch to the XML 1.1 scanners'
//! overrides (`chars11`, `scanner11`, `document11`). `sax` is the API the
//! parsers use; `leaf` holds what the XML-family leaf parsers share.

mod chars;
mod chars11;
mod document;
mod document11;
mod dtd;
mod element;
mod encodings;
mod entity;
mod input;
mod java_reader;
pub(crate) mod leaf;
mod limits;
#[cfg(test)]
mod limits_probe_tests;
mod markup;
mod pipeline;
pub(crate) mod sax;
mod scanner;
mod scanner11;
mod state;
mod stax;

use crate::tika::sink::Halt;
use sax::SaxError;

/// What a Xerces method throws, as the drivers catch it.
#[derive(Debug)]
pub(super) enum Error {
    /// `reportFatalError`: the error handler throws a `SAXParseException`.
    Fatal(String),
    /// `EOFException`, which the drivers turn into the end of the document
    /// or a premature-EOF error.
    Eof,
    /// `MalformedByteSequenceException`, which the drivers report as a
    /// fatal error.
    Malformed(String),
    /// Another `IOException` or a `RuntimeException`: escapes the parse.
    Runtime(String),
    /// The content handler stopped the parse.
    Handler(Halt),
    /// The stream's own failure.
    Sax(SaxError),
    /// The parse depends on what the cause names (state the thread's
    /// pooled Xerces objects kept from an earlier parse).
    Undecidable(crate::tika::Undecidable, String),
}

/// A Xerces step.
pub(super) type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The `SaxError` `parseSAX` throws.
    pub(super) fn into_sax(self) -> SaxError {
        match self {
            Self::Fatal(message) | Self::Malformed(message) => SaxError::Parse(message),
            Self::Eof => SaxError::Parse("Premature end of file.".into()),
            Self::Runtime(message) => SaxError::Other(message),
            Self::Handler(halt) => SaxError::Handler(halt),
            Self::Sax(error) => error,
            Self::Undecidable(cause, reason) => SaxError::Undecidable(cause, reason),
        }
    }
}
