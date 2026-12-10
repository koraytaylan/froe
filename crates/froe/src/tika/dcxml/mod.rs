//! Tika 1.28.5's `DcXMLParser` (`org.apache.tika.parser.xml`), which
//! takes `application/xml` and `image/svg+xml`.
//!
//! `XMLParser.parse` opens the XHTML document and a `p`, then hands the
//! stream to `XMLReaderUtils.parseSAX` (`tika::xml::sax`) with a
//! `TextContentHandler` that writes to the parser's own handler — past
//! `XHTMLContentHandler`, so unfiltered — a space for every start tag and
//! the character data and ignorable whitespace as Xerces delivers them. A
//! `SAXException` becomes `TikaException("XML parse error")`; the `p` is
//! closed in a `finally` block either way, so a failed parse keeps its
//! text up to the error (Oak indexes the failure all the same).
//!
//! Twelve `ElementMetadataHandler`s copy Dublin Core elements
//! (`http://purl.org/dc/elements/1.1/`) into the metadata. The XHTML head
//! is written when the `p` opens, before them, so they never change the
//! text.

use super::metadata::{Metadata, Property, TITLE};
use super::sink::{Document, Step};
use super::xml::leaf::{self, ElementMetadata};
use super::xml::sax::{self, Attribute, ContentHandler};
use super::{ExtractionError, Options};

/// `DcXMLParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.xml.DcXMLParser";

/// `DublinCore.NAMESPACE_URI_DC`.
const DC: &str = "http://purl.org/dc/elements/1.1/";

/// `TikaCoreProperties.KEYWORDS`.
static KEYWORDS: Property = Property::composite(
    Property::bag("dc:subject"),
    &[
        Property::bag("meta:keyword"),
        Property::bag("Keywords"),
        Property::bag("subject"),
    ],
);
/// `TikaCoreProperties.CREATOR`.
pub(crate) static CREATOR: Property = Property::composite(
    Property::bag("dc:creator"),
    &[
        Property::bag("meta:author"),
        Property::bag("creator"),
        Property::bag("Author"),
    ],
);
/// `TikaCoreProperties.DESCRIPTION`.
static DESCRIPTION: Property = Property::composite(
    Property::text("dc:description"),
    &[Property::text("description")],
);
/// `TikaCoreProperties.PUBLISHER`.
static PUBLISHER: Property = Property::composite(
    Property::text("dc:publisher"),
    &[Property::text("publisher")],
);
/// `TikaCoreProperties.CONTRIBUTOR`.
static CONTRIBUTOR: Property = Property::composite(
    Property::bag("dc:contributor"),
    &[Property::text("contributor")],
);
/// `TikaCoreProperties.CREATED`.
pub(crate) static CREATED: Property = Property::composite(
    Property::text("dcterms:created"),
    &[
        Property::text("meta:creation-date"),
        Property::text("Creation-Date"),
    ],
);
/// `TikaCoreProperties.TYPE`.
static TYPE: Property = Property::composite(Property::text("dc:type"), &[Property::text("type")]);
/// `TikaCoreProperties.FORMAT`.
static FORMAT: Property =
    Property::composite(Property::text("dc:format"), &[Property::text("format")]);
/// `TikaCoreProperties.IDENTIFIER`.
static IDENTIFIER: Property = Property::composite(
    Property::text("dc:identifier"),
    &[Property::text("identifier")],
);
/// `TikaCoreProperties.LANGUAGE`.
static LANGUAGE: Property =
    Property::composite(Property::text("dc:language"), &[Property::text("language")]);
/// `TikaCoreProperties.RIGHTS`.
static RIGHTS: Property =
    Property::composite(Property::text("dc:rights"), &[Property::text("rights")]);
/// `TikaCoreProperties.TITLE`.
static DC_TITLE: Property = TITLE;

/// The text the image's Tika writes for an XML document parsed as
/// `media_type` (`application/xml` or `image/svg+xml`), with `metadata`
/// changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (a document
/// Xerces rejects); [`ExtractionError::Undecidable`] where the image's outcome depends on
/// what froe cannot know.
pub fn parse_xml(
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
        let mut handler = Handler::new(document);
        sax::parse_input(content, &input, &mut handler, options.charsets)
    })
}

/// `TeeContentHandler(TextContentHandler(handler, true), the Dublin Core
/// ElementMetadataHandlers…)`.
struct Handler<'d, 'm> {
    document: &'d mut Document<'m>,
    dublin_core: Vec<ElementMetadata>,
}

impl<'d, 'm> Handler<'d, 'm> {
    fn new(document: &'d mut Document<'m>) -> Self {
        let dublin_core = [
            (&DC_TITLE, "title"),
            (&KEYWORDS, "subject"),
            (&CREATOR, "creator"),
            (&DESCRIPTION, "description"),
            (&PUBLISHER, "publisher"),
            (&CONTRIBUTOR, "contributor"),
            (&CREATED, "date"),
            (&TYPE, "type"),
            (&FORMAT, "format"),
            (&IDENTIFIER, "identifier"),
            (&LANGUAGE, "language"),
            (&RIGHTS, "rights"),
        ]
        .into_iter()
        .map(|(property, element)| ElementMetadata::new(DC, element, property))
        .collect();
        Self {
            document,
            dublin_core,
        }
    }
}

impl ContentHandler for Handler<'_, '_> {
    fn start_element(&mut self, uri: &str, local_name: &str, _: &str, _: &[Attribute]) -> Step {
        self.document.characters_raw(&[u16::from(b' ')])?;
        for handler in &mut self.dublin_core {
            handler.start_element(uri, local_name);
        }
        Ok(())
    }

    fn end_element(&mut self, uri: &str, local_name: &str, _: &str) -> Step {
        for handler in &mut self.dublin_core {
            handler.end_element(uri, local_name, self.document.metadata)?;
        }
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        self.document.characters_raw(units)?;
        for handler in &mut self.dublin_core {
            handler.characters(units);
        }
        Ok(())
    }

    fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        self.document.ignorable_whitespace_raw(units)?;
        for handler in &mut self.dublin_core {
            handler.characters(units);
        }
        Ok(())
    }

    fn bytes_read(&mut self, total: u64) {
        self.document.bytes_read = total;
    }
}
