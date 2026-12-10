//! Tika 1.28.5's `SpreadsheetMLParser`
//! (`org.apache.tika.parser.microsoft.xml`), which takes
//! `application/vnd.ms-spreadsheetml` (Excel 2003 XML).
//!
//! An `AbstractXML2003Parser` (see [`crate::tika::wordml`]) whose
//! `ExcelMLHandler` maps, in the spreadsheet namespace and with local
//! names compared lowercased, `Table` to `table` and `tbody`, `Worksheet`
//! to `div`, `Row` to `tr` and `Cell` to `td`. A `Data` element's
//! character data is collected and written, trimmed, at its end (in an
//! `a` when the cell has an `HRef`); other character data is written once
//! a `body` start tag in that namespace was seen.

use super::metadata::Metadata;
use super::sink::{Document, Step};
use super::wordml::xml2003::{self, Properties};
use super::xml::leaf;
use super::xml::sax::{self, Attribute, ContentHandler};
use super::{ExtractionError, Options};

/// `SpreadsheetMLParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.microsoft.xml.SpreadsheetMLParser";

/// `MS_SPREADSHEET_URN`.
const SPREADSHEET: &str = "urn:schemas-microsoft-com:office:spreadsheet";

/// The text the image's Tika writes for a `SpreadsheetML` document parsed
/// as `media_type`, with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (a document
/// Xerces rejects); [`ExtractionError::Undecidable`] where the image's outcome depends on
/// what froe cannot know.
pub fn parse_spreadsheetml(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    xml2003::parse(document, "application/vnd.ms-spreadsheetml", |document| {
        let input = document.input.clone();
        let mut handler = Handler {
            document,
            properties: Properties::new(),
            buffer: Vec::new(),
            has_href: false,
            in_data: false,
            in_body: false,
        };
        sax::parse_input(content, &input, &mut handler, options.charsets)
    })
}

/// `TeeContentHandler(properties, ExcelMLHandler)`.
struct Handler<'d, 'm> {
    document: &'d mut Document<'m>,
    properties: Properties,
    buffer: Vec<u16>,
    /// Whether the current cell's `HRef` is set (its value never reaches
    /// the text).
    has_href: bool,
    in_data: bool,
    in_body: bool,
}

impl ContentHandler for Handler<'_, '_> {
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        _: &str,
        attributes: &[Attribute],
    ) -> Step {
        self.properties.start_element(uri, local_name);
        if uri != SPREADSHEET {
            return Ok(());
        }
        match local_name.to_lowercase().as_str() {
            "body" => self.in_body = true,
            "table" => {
                self.document.start("table")?;
                self.document.start("tbody")?;
            }
            "worksheet" => self.document.start("div")?,
            "row" => self.document.start("tr")?,
            "cell" => {
                self.has_href = xml2003::value_of(attributes, SPREADSHEET, "HRef").is_some();
                self.document.start("td")?;
            }
            "data" => self.in_data = true,
            _ => {}
        }
        Ok(())
    }

    fn end_element(&mut self, uri: &str, local_name: &str, _: &str) -> Step {
        self.properties
            .end_element(uri, local_name, self.document.metadata)?;
        if uri != SPREADSHEET {
            return Ok(());
        }
        match local_name.to_lowercase().as_str() {
            "table" => {
                self.document.end("tbody")?;
                self.document.end("table")?;
            }
            "worksheet" => self.document.end("div")?,
            "row" => self.document.end("tr")?,
            "cell" => self.document.end("td")?,
            "data" => {
                if self.has_href {
                    self.document.start("a")?;
                }
                let text = leaf::trim(&self.buffer).to_vec();
                self.document.characters(&text)?;
                if self.has_href {
                    self.document.end("a")?;
                }
                self.buffer.clear();
                self.in_data = false;
                self.has_href = false;
            }
            _ => {}
        }
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        self.properties.characters(units);
        if self.in_data {
            self.buffer.extend_from_slice(units);
        } else if self.in_body {
            self.document.characters(units)?;
        }
        Ok(())
    }

    fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        self.properties.characters(units);
        Ok(())
    }

    fn bytes_read(&mut self, total: u64) {
        self.document.bytes_read = total;
    }
}
