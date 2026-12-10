//! Tika 1.28.5's `FictionBookParser` (`org.apache.tika.parser.xml`), which
//! takes `application/x-fictionbook+xml`.
//!
//! An `XMLParser` (see [`crate::tika::dcxml`]) whose handler,
//! `BinaryElementsDataHandler`, writes the character data and ignorable
//! whitespace to the parser's own handler — unfiltered, and with no space
//! per element — except inside a `binary` element: there the characters
//! are collected, and at its end decoded as Base64 (commons-codec,
//! leniently) and handed to `ParsingEmbeddedDocumentExtractor.parseEmbedded`
//! with `outputHtml` set, the element's `id` as the resource name and its
//! `content-type` as the type. That writes the resource name (as an `h1`,
//! raw) and then the embedded document's body.
//!
//! "Inside" is literal: every start tag decides afresh whether it is a
//! `binary` element, so a child element ends the binary's collection.
//! The embedded document goes through `registry`, like any other.

use super::embedded::RESOURCE_NAME;
use super::metadata::Metadata;
use super::registry;
use super::sink::{Document, Step};
use super::xml::leaf;
use super::xml::sax::{self, Attribute, ContentHandler};
use super::{ExtractionError, Options};

/// `FictionBookParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.xml.FictionBookParser";

/// The text the image's Tika writes for a `FictionBook` document parsed as
/// `media_type`, with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (a document
/// Xerces rejects); [`ExtractionError::Unsupported`] for input froe does
/// not reproduce: see `tika::xml::sax`, and embedded documents froe does
/// not parse.
pub fn parse_fictionbook(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    leaf::in_paragraph(document, |document| {
        let input = document.input.clone();
        let mut handler = Handler {
            document,
            options,
            binary_mode: false,
            binary_data: Vec::new(),
            metadata: Metadata::new(),
        };
        sax::parse_input(content, &input, &mut handler, options.charsets)
    })
}

/// `BinaryElementsDataHandler`.
struct Handler<'d, 'm, 'o> {
    document: &'d mut Document<'m>,
    options: Options<'o>,
    binary_mode: bool,
    binary_data: Vec<u16>,
    /// The current binary's metadata.
    metadata: Metadata,
}

/// `Attributes.getValue(qName)`.
fn value_of<'a>(attributes: &'a [Attribute], qname: &str) -> Option<&'a [u16]> {
    attributes
        .iter()
        .find(|attribute| attribute.qname == qname)
        .map(|attribute| attribute.value.as_slice())
}

impl ContentHandler for Handler<'_, '_, '_> {
    fn start_element(
        &mut self,
        _: &str,
        local_name: &str,
        _: &str,
        attributes: &[Attribute],
    ) -> Step {
        self.binary_mode = local_name == "binary";
        if self.binary_mode {
            self.binary_data.clear();
            self.metadata = Metadata::new();
            // `Metadata.set(name, null)` removes the name.
            for (name, attribute) in [(RESOURCE_NAME, "id"), ("Content-Type", "content-type")] {
                if let Some(value) = value_of(attributes, attribute) {
                    self.metadata.set_name(name, &leaf::java_string(value));
                }
            }
        }
        Ok(())
    }

    fn end_element(&mut self, _: &str, _: &str, _: &str) -> Step {
        if self.binary_mode {
            let bytes = leaf::decode_base64(&self.binary_data);
            let mut metadata = std::mem::take(&mut self.metadata);
            parse_embedded(self.document, &bytes, &mut metadata, self.options)?;
            self.binary_mode = false;
            self.binary_data.clear();
        }
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        if self.binary_mode {
            self.binary_data.extend_from_slice(units);
            Ok(())
        } else {
            self.document.characters_raw(units)
        }
    }

    fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        self.document.ignorable_whitespace_raw(units)
    }

    fn bytes_read(&mut self, total: u64) {
        self.document.bytes_read = total;
    }
}

/// `ParsingEmbeddedDocumentExtractor.parseEmbedded(stream, handler,
/// metadata, true)` with `handler` the raw handler: the `div` and `h1`
/// reach only `SecureContentHandler`, the resource name and the embedded
/// body go out unfiltered.
fn parse_embedded(
    document: &mut Document<'_>,
    bytes: &[u8],
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Step {
    document.start_raw("div", Some("package-entry"))?;
    if let Some(name) = metadata.get(RESOURCE_NAME).filter(|name| !name.is_empty()) {
        let units: Vec<u16> = name.encode_utf16().collect();
        document.start_raw("h1", None)?;
        document.characters_raw(&units)?;
        document.end_raw("h1");
    }
    registry::parse_embedded_raw_body(document, bytes, metadata, options)?;
    document.end_raw("div");
    Ok(())
}
