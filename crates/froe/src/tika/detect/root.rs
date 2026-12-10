//! `XmlRootExtractor.extractRootElement(byte[])` (tika-core 1.28.5): the
//! namespace and local name of the first `startElement` that
//! `XMLReaderUtils.parseSAX` reports, through froe's port of the image's
//! Xerces.
//!
//! The handler throws as soon as the root arrives, and every exception
//! before then is swallowed — except one caused by a
//! `CharConversionException` (Xerces' `MalformedByteSequenceException`),
//! on which the data is cut to half its length, rounded down to even, and
//! parsed again (TIKA-3596) until it is empty.

use crate::tika::sink::{Halt, Step};
use crate::tika::xml::sax::{self, Attribute, ContentHandler, SaxError};
use crate::tika::{ExtractionError, JavaCharsets};

/// The root element: namespace URI (empty for none) and local name.
pub(super) type Root = (String, String);

/// `ExtractorHandler`.
#[derive(Default)]
struct Extractor {
    /// `rootElement`.
    root: Option<Root>,
}

impl ContentHandler for Extractor {
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        _qname: &str,
        _attributes: &[Attribute],
    ) -> Step {
        self.root = Some((uri.to_owned(), local_name.to_owned()));
        Err(Halt::failed("Aborting: root element received"))
    }

    fn end_element(&mut self, _uri: &str, _local_name: &str, _qname: &str) -> Step {
        Ok(())
    }

    fn characters(&mut self, _units: &[u16]) -> Step {
        Ok(())
    }
}

/// Whether a parse error is a `MalformedByteSequenceException` that
/// Xerces reported as fatal: froe's readers keep the exception's key as
/// the message.
fn is_malformed(message: &str) -> bool {
    message.starts_with("InvalidByte ")
        || message.starts_with("ExpectedByte ")
        || message == "InvalidHighSurrogate"
        || message == "InvalidASCII"
}

/// The root element of `data`, `None` when the parse finds none.
///
/// # Errors
///
/// A decided refusal of the XML port's parse.
pub(super) fn root_element(
    data: &[u8],
    charsets: &dyn JavaCharsets,
) -> Result<Option<Root>, ExtractionError> {
    let mut length = data.len();
    loop {
        let mut extractor = Extractor::default();
        let result = sax::parse(&data[..length], &mut extractor, charsets);
        if extractor.root.is_some() {
            return Ok(extractor.root);
        }
        if let Err(SaxError::Undecidable(cause, reason)) = result {
            return Err(ExtractionError::undecidable(cause, reason));
        }
        match result {
            Err(SaxError::Parse(message)) if is_malformed(&message) => {
                length /= 2;
                if length % 2 == 1 {
                    length -= 1;
                }
                if length == 0 {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        }
    }
}
