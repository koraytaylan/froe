//! `AbstractXML2003Parser`, which `WordMLParser` and `SpreadsheetMLParser`
//! extend: the parse through `XMLReaderUtils.getSAXParser()` (configured
//! as `parseSAX`'s pooled parsers are) into `XHTMLContentHandler`, and the
//! `DocumentProperties` handlers.

use crate::tika::dcxml::{CREATED, CREATOR};
use crate::tika::metadata::{Metadata, Property, TITLE};
use crate::tika::sink::{Document, Step};
use crate::tika::xml::leaf::{self, ElementMetadata};
use crate::tika::xml::sax::{Attribute, SaxError};

/// `MS_DOC_PROPERTIES_URN` (also `MS_OFFICE_PROPERTIES_URN`).
pub(crate) const OFFICE: &str = "urn:schemas-microsoft-com:office:office";

static DOC_TITLE: Property = TITLE;
static LAST_AUTHOR: Property = Property::text("meta:last-author");
static REVISION: Property = Property::text("cp:revision");
static TOTAL_TIME: Property = Property::text("extended-properties:TotalTime");
static SAVE_DATE: Property = Property::text("meta:save-date");
static PAGE_COUNT: Property = Property::text("meta:page-count");
static WORD_COUNT: Property = Property::text("meta:word-count");
static CHARACTER_COUNT: Property = Property::text("meta:character-count");
static CHARACTER_COUNT_WITH_SPACES: Property = Property::text("meta:character-count-with-spaces");
static COMPANY: Property = Property::text("extended-properties:Company");
static LINE_COUNT: Property = Property::text("meta:line-count");
static PARAGRAPH_COUNT: Property = Property::text("meta:paragraph-count");
static VERSION: Property = Property::text("cp:version");

/// `AbstractXML2003Parser.getContentHandler`'s `ElementMetadataHandler`s,
/// which fill the metadata the lazily written XHTML head shows.
pub(crate) struct Properties(Vec<ElementMetadata>);

impl Properties {
    pub(crate) fn new() -> Self {
        Self(
            [
                (&DOC_TITLE, "Title"),
                (&CREATOR, "Author"),
                (&LAST_AUTHOR, "LastAuthor"),
                (&REVISION, "Revision"),
                (&TOTAL_TIME, "TotalTime"),
                (&CREATED, "Created"),
                (&SAVE_DATE, "LastSaved"),
                (&PAGE_COUNT, "Pages"),
                (&WORD_COUNT, "Words"),
                (&CHARACTER_COUNT, "Characters"),
                (&CHARACTER_COUNT_WITH_SPACES, "CharactersWithSpaces"),
                (&COMPANY, "Company"),
                (&LINE_COUNT, "Lines"),
                (&PARAGRAPH_COUNT, "Paragraphs"),
                (&VERSION, "Version"),
            ]
            .into_iter()
            .map(|(property, element)| ElementMetadata::new(OFFICE, element, property))
            .collect(),
        )
    }

    pub(crate) fn start_element(&mut self, uri: &str, local_name: &str) {
        for handler in &mut self.0 {
            handler.start_element(uri, local_name);
        }
    }

    pub(crate) fn end_element(
        &mut self,
        uri: &str,
        local_name: &str,
        metadata: &mut Metadata,
    ) -> Step {
        for handler in &mut self.0 {
            handler.end_element(uri, local_name, metadata)?;
        }
        Ok(())
    }

    /// `characters` and `ignorableWhitespace` alike.
    pub(crate) fn characters(&mut self, units: &[u16]) {
        for handler in &mut self.0 {
            handler.characters(units);
        }
    }
}

/// `AbstractXML2003Parser.parse`: the content type, then the SAX parse
/// (`run`, with the parser's handler over `document`) and the XHTML
/// document's end in a `finally` block.
pub(crate) fn parse(
    document: &mut Document<'_>,
    media_type: &str,
    run: impl FnOnce(&mut Document<'_>) -> Result<(), SaxError>,
) -> Step {
    document.metadata.set_name("Content-Type", media_type);
    let body = leaf::outcome(run(document));
    let tail = document.end_document();
    leaf::finally(body, tail)
}

/// `Attributes.getValue(uri, localName)`.
pub(crate) fn value_of<'a>(
    attributes: &'a [Attribute],
    uri: &str,
    local_name: &str,
) -> Option<&'a [u16]> {
    attributes
        .iter()
        .find(|attribute| attribute.uri == uri && attribute.local_name == local_name)
        .map(|attribute| attribute.value.as_slice())
}
