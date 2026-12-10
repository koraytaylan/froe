//! Tika 1.28.5's `odf.FlatOpenDocumentParser`: a flat `OpenDocument` file
//! (`.fodt`, `.fods`, `.fodp`, `.fodg`), one XML document parsed in one
//! go.
//!
//! `FlatOpenDocumentParserHandler` switches its handler on local names
//! alone, in any namespace: from an element named `meta` to its end the
//! events go to `OpenDocumentMetaParser`'s handlers, from one named `body`
//! to its end to `OpenDocumentBodyHandler` — which here sees the original
//! namespaces, `NSNormalizerContentHandler` sitting behind it — and
//! elsewhere nowhere. So a `text:meta` inside the body sends the rest of
//! the body to the metadata handlers, and its end drops everything up to
//! the end of the body. Ignorable whitespace and `endDocument` go nowhere.
//!
//! `XHTMLContentHandler.endDocument` runs in a `finally`: a parse that
//! throws still writes the head, and a write limit met there replaces the
//! exception.

use super::odf::BodyHandler;
use super::odf::meta::MetaState;
use super::odf::support::value_by_local_name;
use super::sink::{Document, Halt, Step};
use super::xml::sax::{self, Attribute, ContentHandler, SaxError};
use super::{ExtractionError, Metadata, Options};

/// The text the image's Tika writes for `content` parsed by
/// `FlatOpenDocumentParser` as `media_type`, and the metadata it leaves.
///
/// # Errors
///
/// [`ExtractionError::Failed`] where the image's parse throws,
/// [`ExtractionError::Undecidable`] where the image's outcome depends on what froe cannot know.
pub fn parse_flat_odf(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.odf.FlatOpenDocumentParser",
        parse,
    )
}

/// Where `FlatOpenDocumentParserHandler` sends the events.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Current {
    Default,
    Meta,
    Body,
}

/// `FlatOpenDocumentParserHandler`.
struct FlatHandler<'a, 'd> {
    body: BodyHandler<'a, 'd>,
    meta: MetaState,
    current: Current,
    detected: Option<&'static str>,
}

impl FlatHandler<'_, '_> {
    fn dispatch_start(
        &mut self,
        uri: &str,
        local_name: &str,
        qname: &str,
        attributes: &[Attribute],
    ) -> Step {
        match self.current {
            Current::Default => Ok(()),
            Current::Meta => {
                let metadata = self.body.metadata();
                self.meta.start(metadata, uri, local_name, attributes)
            }
            Current::Body => self.body.start_element(uri, local_name, qname, attributes),
        }
    }
}

impl ContentHandler for FlatHandler<'_, '_> {
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        qname: &str,
        attributes: &[Attribute],
    ) -> Step {
        match local_name {
            "meta" => self.current = Current::Meta,
            "body" => self.current = Current::Body,
            _ => {}
        }
        if local_name == "document"
            && let Some(mime) = value_by_local_name(attributes, "mimetype")
        {
            let mime = String::from_utf16_lossy(mime);
            self.detected = match mime.as_str() {
                "application/vnd.oasis.opendocument.text" => {
                    Some("application/vnd.oasis.opendocument.flat.text")
                }
                "application/vnd.oasis.opendocument.presentation" => {
                    Some("application/vnd.oasis.opendocument.flat.presentation")
                }
                "application/vnd.oasis.opendocument.spreadsheet" => {
                    Some("application/vnd.oasis.opendocument.flat.spreadsheet")
                }
                _ => self.detected,
            };
        }
        self.dispatch_start(uri, local_name, qname, attributes)
    }

    fn end_element(&mut self, uri: &str, local_name: &str, qname: &str) -> Step {
        if local_name == "meta" || local_name == "body" {
            self.current = Current::Default;
        }
        match self.current {
            Current::Default => Ok(()),
            Current::Meta => {
                let metadata = self.body.metadata();
                self.meta.end(metadata, uri, local_name)
            }
            Current::Body => self.body.end_element(uri, local_name, qname),
        }
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        match self.current {
            Current::Default => Ok(()),
            Current::Meta => {
                self.meta.characters(units);
                Ok(())
            }
            Current::Body => self.body.characters(units),
        }
    }

    fn bytes_read(&mut self, total: u64) {
        self.body.bytes_read(total);
    }
}

/// `FlatOpenDocumentParser.parse` over the binary's bytes into `document`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    let input = document.input.clone();
    let mut handler = FlatHandler {
        body: BodyHandler::new(document, None),
        meta: MetaState::new(),
        current: Current::Default,
        detected: None,
    };
    let outcome = match sax::parse_input(content, &input, &mut handler, options.charsets) {
        Ok(()) => {
            if let Some(detected) = handler.detected {
                handler.body.metadata().set_name("Content-Type", detected);
            }
            Ok(())
        }
        Err(SaxError::Handler(halt)) => Err(halt),
        Err(SaxError::Parse(message) | SaxError::Other(message)) => Err(Halt::failed(message)),
        Err(SaxError::Undecidable(cause, reason)) => Err(Halt::undecidable(cause, reason)),
    };
    let document = handler.body.document();
    match outcome {
        Ok(()) => document.end_document(),
        Err(halt) if halt.is_refusal() => Err(halt),
        Err(halt) => match document.end_document() {
            Ok(()) => Err(halt),
            Err(replacing) => Err(replacing),
        },
    }
}
