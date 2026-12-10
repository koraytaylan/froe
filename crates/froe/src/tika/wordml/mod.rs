//! Tika 1.28.5's `WordMLParser` (`org.apache.tika.parser.microsoft.xml`),
//! which takes `application/vnd.ms-wordml` (Word 2003 XML).
//!
//! Unlike `XMLParser`, `AbstractXML2003Parser` writes through
//! `XHTMLContentHandler`, whose head is written lazily: the
//! `o:DocumentProperties` handlers (`xml2003`) may have set the title and
//! more metadata by then. Four handlers see every event, in this order:
//!
//! * the `DocumentProperties` `ElementMetadataHandler`s;
//! * `WordMLHandler`: `w:p`, `w:tbl` (with a `tbody`), `w:tr` and `w:tc`
//!   become `p`, `table`, `tr` and `td` — local names compared lowercased,
//!   a `p` inside a `p` closing the first — `w:br` writes a newline, and
//!   character data is written once a `w:body` start tag was seen, except
//!   inside `w:hlink` and `w:pict` (the lowercased start tag is what is
//!   compared, so `w:binData` and `o:DocumentProperties` never start the
//!   exclusion, though their end tags end it);
//! * `HyperlinkHandler`: a `w:hlink`'s character data, trimmed, as an `a`;
//! * `PictHandler`: a `w:pict`'s character data, an `img` at its end, and
//!   `w:binData` decoded (commons-codec Base64) as an embedded document
//!   with no type — `application/octet-stream`, which `EmptyParser` takes.

pub(crate) mod xml2003;

use super::metadata::Metadata;
use super::sink::{Document, Step};
use super::xml::leaf;
use super::xml::sax::{self, Attribute, ContentHandler};
use super::{ExtractionError, Options};
use xml2003::{OFFICE, Properties};

/// `WordMLParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.microsoft.xml.WordMLParser";

/// `WORD_ML_URL`.
const WORD_ML: &str = "http://schemas.microsoft.com/office/word/2003/wordml";
/// `MS_VML_URN`.
const VML: &str = "urn:schemas-microsoft-com:vml";

/// The text the image's Tika writes for a `WordML` document parsed as
/// `media_type`, with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (a document
/// Xerces rejects); [`ExtractionError::Undecidable`] where the image's outcome depends on
/// what froe cannot know.
pub fn parse_wordml(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    xml2003::parse(document, "application/vnd.ms-wordml", |document| {
        let input = document.input.clone();
        let mut handler = Handler {
            document,
            options,
            properties: Properties::new(),
            ignore_characters: false,
            in_body: false,
            in_p: false,
            in_link: false,
            link_cache: Vec::new(),
            in_pict: false,
            in_bin: false,
            pict_name: None,
            buffer: Vec::new(),
            raw_bytes: None,
        };
        sax::parse_input(content, &input, &mut handler, options.charsets)
    })
}

/// `TeeContentHandler(properties, WordMLHandler, HyperlinkHandler,
/// PictHandler)`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the four handlers' own flags"
)]
struct Handler<'d, 'm, 'o> {
    document: &'d mut Document<'m>,
    /// The parse's options, for the embedded pictures.
    options: Options<'o>,
    properties: Properties,
    // WordMLHandler
    ignore_characters: bool,
    in_body: bool,
    in_p: bool,
    // HyperlinkHandler
    in_link: bool,
    link_cache: Vec<u16>,
    // PictHandler
    in_pict: bool,
    in_bin: bool,
    pict_name: Option<String>,
    buffer: Vec<u16>,
    raw_bytes: Option<Vec<u8>>,
}

/// `WORDML_TO_XHTML`.
fn to_xhtml(local_name: &str) -> Option<&'static str> {
    Some(match local_name {
        "p" => "p",
        "tbl" => "table",
        "tr" => "tr",
        "tc" => "td",
        _ => return None,
    })
}

/// `IGNORE_CHARACTERS.contains(new QName(uri, localName))`.
fn ignores_characters(uri: &str, local_name: &str) -> bool {
    (uri == WORD_ML && matches!(local_name, "hlink" | "pict" | "binData"))
        || (uri == OFFICE && local_name == "DocumentProperties")
}

impl Handler<'_, '_, '_> {
    fn word_start(&mut self, uri: &str, local_name: &str) -> Step {
        let local_name = local_name.to_lowercase();
        if uri == WORD_ML {
            if local_name == "body" {
                self.in_body = true;
                return Ok(());
            }
            if let Some(html) = to_xhtml(&local_name) {
                if local_name == "p" {
                    if self.in_p {
                        self.document.end("p")?;
                    }
                    self.in_p = true;
                }
                self.document.start(html)?;
                if html == "table" {
                    self.document.start("tbody")?;
                }
            }
            if local_name == "br" {
                self.document.characters(&[u16::from(b'\n')])?;
            }
        }
        if ignores_characters(uri, &local_name) {
            self.ignore_characters = true;
        }
        Ok(())
    }

    fn word_end(&mut self, uri: &str, local_name: &str) -> Step {
        let mut local_name = local_name.to_owned();
        if uri == WORD_ML {
            local_name = local_name.to_lowercase();
            if let Some(html) = to_xhtml(&local_name) {
                if html == "table" {
                    self.document.end("tbody")?;
                }
                if html == "p" && !self.in_p {
                    self.document.start("p")?;
                }
                self.document.end(html)?;
                if html == "p" {
                    self.in_p = false;
                }
            }
        }
        if ignores_characters(uri, &local_name) {
            self.ignore_characters = false;
        }
        Ok(())
    }

    fn pict_start(&mut self, uri: &str, local_name: &str, attributes: &[Attribute]) {
        if uri == WORD_ML {
            if local_name == "pict" {
                self.in_pict = true;
            } else if local_name == "binData" {
                self.in_bin = true;
                self.pict_name = xml2003::value_of(attributes, WORD_ML, "name")
                    .map(leaf::java_string)
                    .map(|name| name.replacen("wordml://", "", 1));
            }
        }
        // `v:imagedata` only names the embedded document's
        // `ORIGINAL_RESOURCE_NAME`, which the empty parse never shows.
        let _ = VML;
    }

    fn pict_end(&mut self, uri: &str, local_name: &str) -> Step {
        if uri != WORD_ML {
            return Ok(());
        }
        if local_name == "pict" {
            self.in_pict = false;
            self.document.start("img")?;
            self.document.end("img")?;
            self.handle_embedded()?;
        } else if local_name == "binData" {
            self.in_bin = false;
            self.raw_bytes = Some(leaf::decode_base64(&self.buffer));
            self.buffer.clear();
            if !self.in_pict {
                self.handle_embedded()?;
            }
        }
        Ok(())
    }

    /// `PictHandler.handleEmbedded`.
    fn handle_embedded(&mut self) -> Step {
        if let Some(bytes) = self.raw_bytes.take() {
            let mut metadata = Metadata::new();
            if let Some(name) = &self.pict_name {
                metadata.set_name(super::embedded::RESOURCE_NAME, name);
            }
            super::embedded::parse_embedded(
                self.document,
                &bytes,
                &mut metadata,
                false,
                self.options,
            )?;
        }
        self.pict_name = None;
        Ok(())
    }
}

impl ContentHandler for Handler<'_, '_, '_> {
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        _: &str,
        attributes: &[Attribute],
    ) -> Step {
        self.properties.start_element(uri, local_name);
        self.word_start(uri, local_name)?;
        if uri == WORD_ML && local_name == "hlink" {
            self.in_link = true;
        }
        self.pict_start(uri, local_name, attributes);
        Ok(())
    }

    fn end_element(&mut self, uri: &str, local_name: &str, _: &str) -> Step {
        self.properties
            .end_element(uri, local_name, self.document.metadata)?;
        self.word_end(uri, local_name)?;
        if uri == WORD_ML && local_name == "hlink" {
            self.document.start("a")?;
            let text = leaf::trim(&self.link_cache).to_vec();
            self.document.characters(&text)?;
            self.document.end("a")?;
            self.link_cache.clear();
            self.in_link = false;
        }
        self.pict_end(uri, local_name)
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        self.properties.characters(units);
        if !self.ignore_characters && self.in_body {
            self.document.characters(units)?;
        }
        if self.in_link {
            self.link_cache.extend_from_slice(units);
        }
        if self.in_bin {
            self.buffer.extend_from_slice(units);
        } else if self.in_pict {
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
