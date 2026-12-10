//! Tika 1.28.5's `xliff.XLZParser`: a zip of XLIFF 1.2 files, read entry
//! by entry through `ZipInputStream` (the `zip` module).
//!
//! Every entry whose name contains `.xlf` goes to `XLIFF12Parser`, which
//! sets the `Content-Type` and parses the entry with
//! `XLIFF12ContentHandler` into a *second* `XHTMLContentHandler` wrapped
//! around the parser's own. That inner handler writes its own head into
//! the outer one's body: its `html` element ends the outer head, its
//! `head` element vanishes, its `meta` and `title` elements and newlines
//! pass, and its `html` and `body` elements stay open — so every `.xlf`
//! entry adds another inner head, and nests two elements deeper until
//! `SecureContentHandler`'s hundred levels stop the parse. Block
//! elements get two newlines (one from each handler). Neither handler's
//! `endDocument` is ever called, so an archive whose XLIFF writes nothing
//! yields no text at all.
//!
//! `XLIFF12ContentHandler` writes a `div` per `file` (with its `original`
//! attribute as an `h1`, and — a bug kept — the `source-language` value
//! added as `original` metadata), a `div` per `trans-unit`, a `p` per
//! `source` or `target`, and only the characters inside trans-units; at
//! the end of each document it sets `file-count` and `tu-count`.

use std::cell::Cell;
use std::rc::Rc;

use super::odf::support::{self, Entry, XmlEnd, value_by_qname};
use super::sink::{Document, Halt, Step};
use super::xml::sax::{Attribute, ContentHandler};
use super::{ExtractionError, Metadata, Options};

/// The text the image's Tika writes for `content` parsed by `XLZParser`
/// as `media_type`, and the metadata it leaves.
///
/// # Errors
///
/// [`ExtractionError::Failed`] where the image's parse throws,
/// [`ExtractionError::Undecidable`] where the image's outcome depends on what froe cannot know.
pub fn parse_xlz(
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
        "org.apache.tika.parser.xliff.XLZParser",
        parse,
    )
}

/// `XLZParser.parse` over the binary's bytes into `document`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    support::each_entry(content, document, |zip_entry, entry, document| {
        if zip_entry.name.contains(".xlf") {
            parse_xliff(entry, document, options)
        } else {
            Ok(())
        }
    })
}

/// `XLIFF12Parser.parse`: every exception escapes.
fn parse_xliff(
    entry: &mut Entry<'_, '_>,
    document: &mut Document<'_>,
    options: Options<'_>,
) -> Step {
    document
        .metadata
        .set_name("Content-Type", "application/x-xliff+xml");
    let mut handler = Xliff {
        inner: Inner {
            document,
            head_started: false,
            head_ended: false,
        },
        files: 0,
        trans_units: 0,
        in_trans_unit: false,
        position: entry.position(),
    };
    match entry.parse_xml(&mut handler, options.charsets)? {
        XmlEnd::Done => Ok(()),
        XmlEnd::Handler(halt) => Err(halt),
        XmlEnd::Parse(message) | XmlEnd::Io(message) => Err(Halt::failed(message)),
    }
}

/// Block elements `XHTMLContentHandler` ends with a newline, among those
/// `XLIFF12ContentHandler` writes.
const ENDLINE: [&str; 3] = ["div", "h1", "p"];

/// The inner `XHTMLContentHandler`, whose events reach the outer one
/// (`document`).
struct Inner<'a, 'd> {
    document: &'a mut Document<'d>,
    head_started: bool,
    head_ended: bool,
}

impl Inner<'_, '_> {
    /// `lazyStartHead`: `html` ends the outer head and opens an element
    /// in its body (never closed); `head` the outer handler drops; the
    /// newlines pass.
    fn lazy_start_head(&mut self) -> Step {
        if !self.head_started {
            self.head_started = true;
            self.document.start("html")?;
            self.document.newline()?;
            self.document.newline()?;
        }
        Ok(())
    }

    /// `lazyEndHead(false)`.
    fn lazy_end_head(&mut self) -> Step {
        self.lazy_start_head()?;
        if self.head_ended {
            return Ok(());
        }
        self.head_ended = true;
        for _ in 0..self.document.metadata.head_value_count() {
            self.document.start("meta")?;
            self.document.end("meta")?;
            self.document.newline()?;
        }
        self.document.start("title")?;
        let title: Vec<u16> = self
            .document
            .metadata
            .get("dc:title")
            .map(|title| title.encode_utf16().collect())
            .unwrap_or_default();
        // An empty title is still a `characters` call, which ends the
        // outer head.
        self.document.characters(&title)?;
        self.document.end("title")?;
        self.document.newline()?;
        // `head` ends (dropped), then `body` opens, never closed either:
        // each entry nests two elements deeper.
        self.document.newline()?;
        self.document.start("body")
    }

    /// `startElement(name)` of a body element.
    fn start(&mut self, name: &str) -> Step {
        self.lazy_end_head()?;
        self.document.start(name)
    }

    /// `endElement(name)`: the outer handler's newline, then its own.
    fn end(&mut self, name: &str) -> Step {
        self.document.end(name)?;
        if ENDLINE.contains(&name) {
            self.document.newline()?;
        }
        Ok(())
    }

    /// `characters`.
    fn characters(&mut self, units: &[u16]) -> Step {
        self.lazy_end_head()?;
        self.document.characters(units)
    }
}

/// `XLIFF12ContentHandler`.
struct Xliff<'a, 'd> {
    inner: Inner<'a, 'd>,
    files: i32,
    trans_units: i32,
    in_trans_unit: bool,
    position: Rc<Cell<u64>>,
}

impl Xliff<'_, '_> {
    /// `metadata.add(name, value)`: a null value adds nothing the head
    /// counts. Only the head reads these values.
    fn add(&mut self, name: &str, value: Option<&[u16]>) {
        if let Some(value) = value {
            let value = crate::tika::metadata::head_value(value);
            self.inner.document.metadata.add_name(name, &value);
        }
    }

    fn start_file(&mut self, attributes: &[Attribute]) -> Step {
        self.files = self.files.wrapping_add(1);
        self.add("original", value_by_qname(attributes, "source-language"));
        self.inner.start("div")?;
        self.inner.start("h1")?;
        if let Some(original) = value_by_qname(attributes, "original")
            && !original.is_empty()
        {
            self.inner.characters(original)?;
        }
        self.inner.end("h1")?;
        self.add(
            "source-language",
            value_by_qname(attributes, "source-language"),
        );
        self.add(
            "target-language",
            value_by_qname(attributes, "target-language"),
        );
        Ok(())
    }
}

impl ContentHandler for Xliff<'_, '_> {
    fn start_element(
        &mut self,
        _uri: &str,
        local_name: &str,
        _qname: &str,
        attributes: &[Attribute],
    ) -> Step {
        match local_name {
            "file" => self.start_file(attributes),
            "trans-unit" => {
                self.trans_units = self.trans_units.wrapping_add(1);
                self.in_trans_unit = true;
                self.inner.start("div")
            }
            "source" | "target" => self.inner.start("p"),
            _ => Ok(()),
        }
    }

    fn end_element(&mut self, _uri: &str, local_name: &str, _qname: &str) -> Step {
        match local_name {
            "file" => self.inner.end("div"),
            "trans-unit" => {
                self.in_trans_unit = false;
                self.inner.end("div")
            }
            "source" | "target" => self.inner.end("p"),
            _ => Ok(()),
        }
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        if self.in_trans_unit && !units.is_empty() {
            self.inner.characters(units)?;
        }
        Ok(())
    }

    fn bytes_read(&mut self, _total: u64) {
        self.inner.document.bytes_read = self.position.get();
    }

    fn end_document(&mut self) -> Step {
        let metadata = &mut *self.inner.document.metadata;
        metadata.set_name("file-count", &self.files.to_string());
        metadata.set_name("tu-count", &self.trans_units.to_string());
        Ok(())
    }
}
