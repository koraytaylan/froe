//! Tika 1.28.5's `indesign.IDMLParser`: an `InDesign` Markup Language
//! package, read entry by entry through `ZipInputStream` (the
//! `zip` module).
//!
//! `mimetype` sets the `Content-Type`; `META-INF/metadata.xml` goes to
//! `XMPMetadataExtractor`, which swallows every `Throwable` — the image
//! lacks xmpbox, so it adds nothing; a name containing `MasterSpreads`,
//! `Spreads/Spread` or `Stories` is parsed with
//! `ContentAndMetadataHandler`, which writes each `Content` element as a
//! paragraph. For the spreads, `Integer.parseInt` of the first
//! `PageCount` attribute of a `Spread` or `MasterSpread` element follows
//! (no such attribute: `NumberFormatException`). Any exception fails the
//! parse at once. At the end the three page counts are set and
//! `endDocument` writes the head if no content did.

use std::cell::Cell;
use std::rc::Rc;

use super::odf::support::{self, Entry, JavaInt, XmlEnd, value_by_qname};
use super::sink::{Document, Halt, Step};
use super::xml::sax::{Attribute, ContentHandler};
use super::{ExtractionError, Metadata, Options};

/// The text the image's Tika writes for `content` parsed by `IDMLParser`
/// as `media_type`, and the metadata it leaves.
///
/// # Errors
///
/// [`ExtractionError::Failed`] where the image's parse throws,
/// [`ExtractionError::Undecidable`] where the image's outcome depends on what froe cannot know.
pub fn parse_idml(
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
        "org.apache.tika.parser.indesign.IDMLParser",
        parse,
    )
}

/// `IDMLParser.parse` over the binary's bytes into `document`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    // The counts are fields of the parser instance, which the image keeps
    // from one parse to the next: these are what a fresh instance sets.
    // Only their number shows in the text.
    let mut counts = Counts::default();
    support::each_entry(content, document, |zip_entry, entry, document| {
        handle_entry(&zip_entry.name, entry, document, options, &mut counts)
    })?;
    let total = counts.pages.wrapping_add(counts.master_spreads);
    let metadata = &mut *document.metadata;
    metadata.set_name("SpreadPageCount", &counts.pages.to_string());
    metadata.set_name("MasterSpreadPageCount", &counts.master_spreads.to_string());
    metadata.set_name("TotalPageCount", &total.to_string());
    document.end_document()
}

/// `pageCount` and `masterSpreadCount`.
#[derive(Default)]
struct Counts {
    pages: i32,
    master_spreads: i32,
}

/// `handleZipEntry`.
fn handle_entry(
    name: &str,
    entry: &mut Entry<'_, '_>,
    document: &mut Document<'_>,
    options: Options<'_>,
    counts: &mut Counts,
) -> Step {
    if name == "mimetype" {
        let bytes = entry.read_all()?;
        let value = String::from_utf8_lossy(&bytes).into_owned();
        document.metadata.set_name("Content-Type", &value);
        Ok(())
    } else if name.contains("MasterSpreads") || name.contains("Spreads/Spread") {
        let master = name.contains("MasterSpreads");
        let page_count = extract(entry, document, options)?;
        // `Integer.parseInt(embeddedMeta.get("PageCount"))`; JDK 21's
        // message for a null argument carries no `: null` suffix.
        let Some(page_count) = page_count else {
            return Err(Halt::failed(
                "java.lang.NumberFormatException: Cannot parse null string",
            ));
        };
        match support::parse_int(&page_count) {
            JavaInt::Value(count) => {
                let field = if master {
                    &mut counts.master_spreads
                } else {
                    &mut counts.pages
                };
                *field = field.wrapping_add(count);
                Ok(())
            }
            JavaInt::Invalid => Err(Halt::failed(format!(
                "java.lang.NumberFormatException: For input string: \"{page_count}\""
            ))),
        }
    } else if name.contains("Stories") {
        extract(entry, document, options).map(|_| ())
    } else {
        // `META-INF/metadata.xml` included: `XMPMetadataExtractor` fails to
        // link xmpbox and swallows it.
        Ok(())
    }
}

/// `ContentAndMetadataHandler`.
struct ContentHandlerState<'a, 'd> {
    document: &'a mut Document<'d>,
    in_content: bool,
    position: Rc<Cell<u64>>,
    /// The first non-null `PageCount` the spreads added.
    page_count: Option<String>,
}

impl ContentHandler for ContentHandlerState<'_, '_> {
    fn start_element(
        &mut self,
        _uri: &str,
        local_name: &str,
        _qname: &str,
        attributes: &[Attribute],
    ) -> Step {
        if (local_name == "Spread" || local_name == "MasterSpread")
            && self.page_count.is_none()
            && let Some(value) = value_by_qname(attributes, "PageCount")
        {
            self.page_count = Some(support::string(value));
        }
        if local_name == "Content" {
            self.in_content = true;
            self.document.start("p")?;
        }
        Ok(())
    }

    fn end_element(&mut self, _uri: &str, local_name: &str, _qname: &str) -> Step {
        if local_name == "Content" {
            self.in_content = false;
            self.document.end("p")?;
        }
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        if self.in_content {
            self.document.characters(units)?;
        }
        Ok(())
    }

    fn bytes_read(&mut self, _total: u64) {
        self.document.bytes_read = self.position.get();
    }
}

/// `ContentAndMetadataExtractor.extract`: every exception escapes. The
/// first `PageCount` value, if any.
fn extract(
    entry: &mut Entry<'_, '_>,
    document: &mut Document<'_>,
    options: Options<'_>,
) -> Result<Option<String>, Halt> {
    let mut handler = ContentHandlerState {
        document,
        in_content: false,
        position: entry.position(),
        page_count: None,
    };
    match entry.parse_xml(&mut handler, options.charsets)? {
        XmlEnd::Done => Ok(handler.page_count),
        XmlEnd::Handler(halt) => Err(halt),
        XmlEnd::Parse(message) | XmlEnd::Io(message) => Err(Halt::failed(message)),
    }
}
