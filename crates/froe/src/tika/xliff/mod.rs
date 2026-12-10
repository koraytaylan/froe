//! Tika 1.28.5's `XLIFF12Parser` (`org.apache.tika.parser.xliff`), which
//! takes `application/x-xliff+xml`.
//!
//! The parser sets the content type and hands the stream to
//! `XMLReaderUtils.parseSAX` with `XLIFF12ContentHandler`, which writes to
//! an `XHTMLContentHandler` (compared by local name alone):
//!
//! * `file` opens a `div` and writes its `original` attribute as an `h1`,
//!   after adding its `source-language` as the `original` metadata — the
//!   head, written with the first element, may show that value;
//! * `trans-unit` opens a `div` with the element's attributes (a `class`
//!   of `package-entry` counts towards `SecureContentHandler`'s nesting
//!   limit), and character data is written while one is open;
//! * `source` and `target` open a `p`.
//!
//! The XHTML document is never ended: a document without any of those
//! elements writes nothing at all. Nothing is caught, so a document Xerces
//! rejects fails the parse.

use super::metadata::{Metadata, head_value};
use super::sink::{Document, Step};
use super::xml::leaf;
use super::xml::sax::{self, Attribute, ContentHandler};
use super::{ExtractionError, Options};

/// `XLIFF12Parser`'s class name.
const CLASS: &str = "org.apache.tika.parser.xliff.XLIFF12Parser";

/// The text the image's Tika writes for an XLIFF 1.2 document parsed as
/// `media_type`, with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (a document
/// Xerces rejects); [`ExtractionError::Undecidable`] where the image's outcome depends on
/// what froe cannot know.
pub fn parse_xliff(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    document
        .metadata
        .set_name("Content-Type", "application/x-xliff+xml");
    let input = document.input.clone();
    let mut handler = Handler {
        document,
        files: 0,
        trans_units: 0,
        in_trans_unit: false,
    };
    leaf::outcome(sax::parse_input(
        content,
        &input,
        &mut handler,
        options.charsets,
    ))
}

/// `XLIFF12ContentHandler`.
struct Handler<'d, 'm> {
    document: &'d mut Document<'m>,
    files: usize,
    trans_units: usize,
    in_trans_unit: bool,
}

/// `Attributes.getValue(qName)` as a Java string.
fn value_of(attributes: &[Attribute], qname: &str) -> Option<String> {
    attributes
        .iter()
        .find(|attribute| attribute.qname == qname)
        .map(|attribute| head_value(&attribute.value))
}

impl Handler<'_, '_> {
    /// `Metadata.add(name, value)`; a `null` value is never written to the
    /// head, so it is not kept.
    fn add(&mut self, name: &str, value: Option<&str>) {
        if let Some(value) = value {
            self.document.metadata.add_name(name, value);
        }
    }
}

impl ContentHandler for Handler<'_, '_> {
    fn start_element(
        &mut self,
        _: &str,
        local_name: &str,
        _: &str,
        attributes: &[Attribute],
    ) -> Step {
        if local_name == "file" {
            self.files += 1;
            let source_language = value_of(attributes, "source-language");
            self.add("original", source_language.as_deref());
            self.document.start("div")?;
            self.document.start("h1")?;
            if let Some(original) =
                value_of(attributes, "original").filter(|value| !value.is_empty())
            {
                let units: Vec<u16> = original.encode_utf16().collect();
                self.document.characters(&units)?;
            }
            self.document.end("h1")?;
            self.add("source-language", source_language.as_deref());
            if let Some(target) = value_of(attributes, "target-language") {
                self.add("target-language", Some(&target));
            }
        }
        if local_name == "trans-unit" {
            self.trans_units += 1;
            self.in_trans_unit = true;
            let class = attributes
                .iter()
                .find(|attribute| attribute.qname == "class")
                .map(|attribute| String::from_utf16_lossy(&attribute.value));
            self.document.start_with_class("div", class.as_deref())?;
        }
        if local_name == "source" || local_name == "target" {
            self.document.start("p")?;
        }
        Ok(())
    }

    fn end_element(&mut self, _: &str, local_name: &str, _: &str) -> Step {
        match local_name {
            "file" => self.document.end("div"),
            "trans-unit" => {
                self.in_trans_unit = false;
                self.document.end("div")
            }
            "source" | "target" => self.document.end("p"),
            _ => Ok(()),
        }
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        if self.in_trans_unit && !units.is_empty() {
            self.document.characters(units)?;
        }
        Ok(())
    }

    fn end_document(&mut self) -> Step {
        let metadata = &mut *self.document.metadata;
        metadata.set_name("file-count", &self.files.to_string());
        metadata.set_name("tu-count", &self.trans_units.to_string());
        Ok(())
    }

    fn bytes_read(&mut self, total: u64) {
        self.document.bytes_read = total;
    }
}
