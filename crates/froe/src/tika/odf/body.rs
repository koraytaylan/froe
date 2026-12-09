//! `OpenDocumentBodyHandler` (with the `ElementMappingContentHandler` it
//! extends) and, in front of it for `content.xml` and `styles.xml`,
//! `NSNormalizerContentHandler`: the ODF body as XHTML events.
//!
//! Only characters of the current element pass when it is a text node
//! (`text:` but `page-number`/`page-count`, `svg:title`, `svg:desc`), and
//! nothing inside `text:*-template`, `text:*-style` or
//! `table:covered-table-cell`. Paragraphs nested in paragraphs become
//! spaces, `text:s` one space, `text:tab`/`text:tab-stop` a tab; lists,
//! list items, tables, rows, cells, line breaks, text boxes and links
//! map to XHTML elements, and text styles to `b`/`i`/`u`.
//!
//! Quirks kept: `NSNormalizerContentHandler` maps element namespaces but
//! passes the original attributes, a heading's and an annotation's end go
//! out in a non-XHTML namespace (so no newline follows them), and
//! `draw:image` writes an `img` even where everything else is filtered.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::support::{JavaInt, java_digit, parse_int, string, units_eq, value_by_name};
use crate::tika::sink::{Document, Halt, Step};
use crate::tika::xml::sax::{Attribute, ContentHandler};

pub(super) const TEXT_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const TABLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const STYLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FO_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const OFFICE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const SVG_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
const PRESENTATION_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0";
const DRAW_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";

/// `NSNormalizerContentHandler.mapOldNS`.
pub(super) fn map_old_ns(uri: &str) -> std::borrow::Cow<'_, str> {
    match uri.strip_prefix("http://openoffice.org/2000/") {
        Some(rest) => format!("urn:oasis:names:tc:opendocument:xmlns:{rest}:1.0").into(),
        None => uri.into(),
    }
}

/// `MAPPINGS`: the elements `ElementMappingContentHandler` passes on, as
/// XHTML. (`text:p`, `text:span`, `text:note`, `office:annotation` and
/// `presentation:notes` have entries too, but are handled before.)
fn mapping(uri: &str, local_name: &str) -> Option<&'static str> {
    Some(match (uri, local_name) {
        (TEXT_NS, "line-break") => "br",
        (TEXT_NS, "list-item") => "li",
        (TEXT_NS | DRAW_NS, "a") => "a",
        (TEXT_NS, "p") => "p",
        (TEXT_NS, "note" | "span")
        | (OFFICE_NS, "annotation")
        | (PRESENTATION_NS, "notes")
        | (SVG_NS, "title" | "desc") => "span",
        (DRAW_NS, "object") => "object",
        (DRAW_NS, "text-box") => "div",
        (TABLE_NS, "table") => "table",
        (TABLE_NS, "table-row") => "tr",
        (TABLE_NS, "table-cell") => "td",
        _ => return None,
    })
}

/// `TextStyle`, shared by reference as the Java objects are.
#[derive(Clone, Copy, Debug, Default)]
struct TextStyle {
    italic: bool,
    bold: bool,
    underlined: bool,
}

type Style = Rc<RefCell<TextStyle>>;

/// `OpenDocumentBodyHandler` writing to the parser's `XHTMLContentHandler`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors OpenDocumentBodyHandler's fields one to one"
)]
pub(crate) struct BodyHandler<'a, 'd> {
    document: &'a mut Document<'d>,
    /// The zip stream's position, for a compressed document, whose
    /// `NSNormalizerContentHandler` sits in front; `None` for a flat
    /// document, whose body handler sees the namespaces unnormalized and
    /// whose stream is the one Xerces reads.
    position: Option<Rc<Cell<u64>>>,
    text_nodes: Vec<bool>,
    node_depth: usize,
    completely_filtered: usize,
    headings: Vec<&'static str>,
    paragraph_styles: HashMap<String, Style>,
    text_styles: HashMap<String, Style>,
    paragraph_style_name: Option<String>,
    text_style: Option<Style>,
    text_style_name: Option<String>,
    underlined: bool,
    bold: bool,
    italic: bool,
    wrote_style_tags: bool,
    in_binary_data: bool,
    paragraph_depth: i32,
    /// A `RuntimeException` the handler threw (`NumberFormatException`),
    /// which escapes the parse rather than being collected.
    pub(crate) runtime: Option<String>,
    /// Whether `endDocument` reached the handler.
    pub(crate) end_document: bool,
}

impl<'a, 'd> BodyHandler<'a, 'd> {
    /// A handler over `document`.
    pub(crate) fn new(document: &'a mut Document<'d>, position: Option<Rc<Cell<u64>>>) -> Self {
        Self {
            document,
            position,
            text_nodes: Vec::new(),
            node_depth: 0,
            completely_filtered: 0,
            headings: Vec::new(),
            paragraph_styles: HashMap::new(),
            text_styles: HashMap::new(),
            paragraph_style_name: None,
            text_style: None,
            text_style_name: None,
            underlined: false,
            bold: false,
            italic: false,
            wrote_style_tags: false,
            in_binary_data: false,
            paragraph_depth: 0,
            runtime: None,
            end_document: false,
        }
    }

    /// The `Metadata` the document writes its head from.
    pub(crate) fn metadata(&mut self) -> &mut crate::tika::Metadata {
        self.document.metadata
    }

    /// The document the handler writes to.
    pub(crate) fn document(&mut self) -> &mut Document<'d> {
        self.document
    }

    fn runtime(&mut self, message: String) -> Halt {
        self.runtime = Some(message.clone());
        Halt::failed(message)
    }

    /// `Integer.parseInt`, a `NumberFormatException` escaping the parse.
    fn int(&mut self, text: &str) -> Result<i32, Halt> {
        match parse_int(text) {
            JavaInt::Value(value) => Ok(value),
            JavaInt::Invalid => Err(self.runtime(format!(
                "java.lang.NumberFormatException: For input string: \"{text}\""
            ))),
        }
    }

    /// `getXHTMLHeaderTagName`.
    fn heading(&mut self, attributes: &[Attribute]) -> Result<&'static str, Halt> {
        let Some(level) = value_by_name(attributes, TEXT_NS, "outline-level") else {
            return Ok("h1");
        };
        let level = string(level)?;
        Ok(match self.int(&level)? {
            depth if depth >= 6 => "h6",
            depth if depth <= 1 => "h1",
            2 => "h2",
            3 => "h3",
            4 => "h4",
            _ => "h5",
        })
    }

    fn style_named(
        map: &HashMap<String, Style>,
        name: Option<&[u16]>,
    ) -> Result<Option<Style>, Halt> {
        Ok(match name {
            Some(name) => map.get(&string(name)?).cloned(),
            None => None,
        })
    }

    fn start_paragraph(&mut self, style_name: Option<&[u16]>) -> Step {
        if self.paragraph_depth == 0 {
            self.document.start("p")?;
            if style_name.is_some() {
                self.text_style = Self::style_named(&self.paragraph_styles, style_name)?;
            }
            self.wrote_style_tags = false;
        } else {
            self.document.characters(&[u16::from(b' ')])?;
        }
        self.paragraph_depth += 1;
        Ok(())
    }

    fn end_paragraph(&mut self) -> Step {
        self.close_style_tags()?;
        if self.paragraph_depth == 1 {
            self.document.end("p")?;
        } else {
            self.document.characters(&[u16::from(b' ')])?;
        }
        self.paragraph_depth -= 1;
        Ok(())
    }

    fn update_style_tags(&mut self) -> Step {
        let Some(style) = self.text_style.clone() else {
            return self.close_style_tags();
        };
        let style = *style.borrow();
        if style.bold != self.bold {
            if self.underlined {
                self.document.end("u")?;
                self.underlined = false;
            }
            if self.italic {
                self.document.end("i")?;
                self.italic = false;
            }
            if style.bold {
                self.document.start("b")?;
            } else {
                self.document.end("b")?;
            }
            self.bold = style.bold;
        }
        if style.italic != self.italic {
            if self.underlined {
                self.document.end("u")?;
                self.underlined = false;
            }
            if style.italic {
                self.document.start("i")?;
            } else {
                self.document.end("i")?;
            }
            self.italic = style.italic;
        }
        if style.underlined != self.underlined {
            if style.underlined {
                self.document.start("u")?;
            } else {
                self.document.end("u")?;
            }
            self.underlined = style.underlined;
        }
        Ok(())
    }

    fn close_style_tags(&mut self) -> Step {
        if self.underlined {
            self.document.end("u")?;
            self.underlined = false;
        }
        if self.italic {
            self.document.end("i")?;
            self.italic = false;
        }
        if self.bold {
            self.document.end("b")?;
            self.bold = false;
        }
        self.text_style = None;
        self.wrote_style_tags = false;
        Ok(())
    }

    /// The `style:` and `text:list-style` bookkeeping of `startElement`.
    fn start_style(&mut self, uri: &str, local_name: &str, attributes: &[Attribute]) -> Step {
        if uri == STYLE_NS && local_name == "style" {
            let family = value_by_name(attributes, STYLE_NS, "family");
            let name = value_by_name(attributes, STYLE_NS, "name")
                .map(string)
                .transpose()?;
            if family.is_some_and(|family| units_eq(family, "text")) {
                self.text_style = Some(Style::default());
                self.text_style_name = name;
            } else if family.is_some_and(|family| units_eq(family, "paragraph")) {
                self.text_style = Some(Style::default());
                self.paragraph_style_name = name;
            }
        } else if uri == TEXT_NS && local_name == "list-style" {
            // `ListStyle` only chooses `ul` or `ol`, both block elements
            // alike for the text.
        } else if let Some(style) = self.text_style.clone()
            && uri == STYLE_NS
            && local_name == "text-properties"
        {
            let font_style = value_by_name(attributes, FO_NS, "font-style");
            if font_style
                .is_some_and(|value| units_eq(value, "italic") || units_eq(value, "oblique"))
            {
                style.borrow_mut().italic = true;
            }
            if let Some(weight) = value_by_name(attributes, FO_NS, "font-weight") {
                let weight = string(weight)?;
                if weight == "bold" || weight == "bolder" || self.heavy(&weight)? {
                    style.borrow_mut().bold = true;
                }
            }
            if value_by_name(attributes, STYLE_NS, "text-underline-style")
                .is_some_and(|value| !units_eq(value, "none"))
            {
                style.borrow_mut().underlined = true;
            }
        }
        Ok(())
    }

    /// `Character.isDigit(fontWeight.charAt(0)) && Integer.valueOf(fontWeight) > 500`.
    fn heavy(&mut self, weight: &str) -> Result<bool, Halt> {
        let Some(first) = weight.encode_utf16().next() else {
            // `charAt(0)` of "": `StringIndexOutOfBoundsException`.
            return Err(self.runtime(
                "java.lang.StringIndexOutOfBoundsException: index 0, length 0".to_owned(),
            ));
        };
        if java_digit(first).is_none() {
            return Ok(false);
        }
        Ok(self.int(weight)? > 500)
    }

    fn is_text_node(uri: &str, local_name: &str) -> bool {
        (uri == TEXT_NS && local_name != "page-number" && local_name != "page-count")
            || (uri == SVG_NS && (local_name == "title" || local_name == "desc"))
    }

    fn needs_complete_filtering(uri: &str, local_name: &str) -> bool {
        if uri == TEXT_NS {
            return local_name.ends_with("-template") || local_name.ends_with("-style");
        }
        uri == TABLE_NS && local_name == "covered-table-cell"
    }

    fn start(&mut self, uri: &str, local_name: &str, attributes: &[Attribute]) -> Step {
        if uri == DRAW_NS && local_name == "image" {
            self.document.start("img")?;
            self.document.end("img")?;
        }
        if local_name == "binary-data" {
            self.in_binary_data = true;
            return Ok(());
        }
        self.start_style(uri, local_name, attributes)?;
        if self.text_nodes.len() <= self.node_depth {
            self.text_nodes.resize(self.node_depth + 1, false);
        }
        self.text_nodes[self.node_depth] = Self::is_text_node(uri, local_name);
        self.node_depth += 1;
        if Self::needs_complete_filtering(uri, local_name) {
            self.completely_filtered += 1;
        }
        if self.completely_filtered != 0 {
            return Ok(());
        }
        let style_name = || value_by_name(attributes, TEXT_NS, "style-name");
        match (uri == TEXT_NS, local_name) {
            (true, "h") => {
                let heading = self.heading(attributes)?;
                self.headings.push(heading);
                self.document.start(heading)
            }
            // `startList`: `ul` or `ol` by the list style.
            (true, "list") => self.document.start("ul"),
            (true, "span") => {
                if style_name().is_some() {
                    self.text_style = Self::style_named(&self.text_styles, style_name())?;
                    self.wrote_style_tags = false;
                }
                Ok(())
            }
            (true, "p") => self.start_paragraph(style_name()),
            (true, "s") => self.document.characters(&[u16::from(b' ')]),
            (_, "annotation" | "note" | "notes") => {
                self.close_style_tags()?;
                // `startElement(XHTML, "span", "p", …)`: the handler sees
                // the qualified name `p`.
                self.document.start("p")
            }
            _ => match mapping(uri, local_name) {
                Some(target) => self.document.start(target),
                None => Ok(()),
            },
        }
    }

    fn end(&mut self, uri: &str, local_name: &str) -> Step {
        if local_name == "binary-data" {
            // `processBinaryData`: the decoded bytes go to an embedded
            // parse with no type, which `TypeDetector` makes
            // `application/octet-stream` and so `EmptyParser`, whose body
            // is empty.
            self.in_binary_data = false;
            return Ok(());
        }
        if uri == STYLE_NS
            && local_name == "style"
            && let Some(style) = self.text_style.clone()
        {
            if let Some(name) = self.text_style_name.take() {
                self.text_styles.insert(name, style);
                self.text_style = None;
            } else if let Some(name) = self.paragraph_style_name.take() {
                self.paragraph_styles.insert(name, style);
                self.text_style = None;
            }
        }
        if self.completely_filtered == 0 {
            match (uri == TEXT_NS, local_name) {
                (true, "h") => {
                    // `endElement(TEXT_NS, hN, hN)`: not XHTML, no newline.
                    self.headings.pop();
                    self.document.end("")?;
                }
                (true, "list") => self.document.end("ul")?,
                (true, "span") => {
                    self.text_style = None;
                    self.wrote_style_tags = false;
                }
                (true, "p") => self.end_paragraph()?,
                (_, "annotation" | "note" | "notes") => {
                    self.close_style_tags()?;
                    self.document.end("")?;
                }
                _ => {
                    if let Some(target) = mapping(uri, local_name) {
                        self.document.end(target)?;
                    }
                }
            }
            if uri == TEXT_NS && (local_name == "tab-stop" || local_name == "tab") {
                self.text(&[u16::from(b'\t')])?;
            }
        }
        if Self::needs_complete_filtering(uri, local_name) {
            self.completely_filtered -= 1;
        }
        self.node_depth -= 1;
        Ok(())
    }

    /// `characters`.
    fn text(&mut self, units: &[u16]) -> Step {
        if self.in_binary_data {
            return Ok(());
        }
        if self.completely_filtered == 0
            && self.node_depth > 0
            && self.text_nodes[self.node_depth - 1]
        {
            if !self.wrote_style_tags {
                self.update_style_tags()?;
                self.wrote_style_tags = true;
            }
            self.document.characters(units)?;
        }
        Ok(())
    }

    fn uri<'u>(&self, uri: &'u str) -> std::borrow::Cow<'u, str> {
        if self.position.is_some() {
            map_old_ns(uri)
        } else {
            uri.into()
        }
    }
}

impl ContentHandler for BodyHandler<'_, '_> {
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        _qname: &str,
        attributes: &[Attribute],
    ) -> Step {
        let uri = self.uri(uri);
        self.start(&uri, local_name, attributes)
    }

    fn end_element(&mut self, uri: &str, local_name: &str, _qname: &str) -> Step {
        let uri = self.uri(uri);
        self.end(&uri, local_name)
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        self.text(units)
    }

    fn ignorable_whitespace(&mut self, _units: &[u16]) -> Step {
        // Passed on to `XHTMLContentHandler`, which writes it; Xerces
        // reports it only under a DTD declaring element content.
        Err(Halt::unsupported(
            "ignorable whitespace in an ODF body, which only a DTD makes Xerces report",
        ))
    }

    fn end_document(&mut self) -> Step {
        self.end_document = true;
        Ok(())
    }

    fn bytes_read(&mut self, total: u64) {
        self.document.bytes_read = self
            .position
            .as_ref()
            .map_or(total, |position| position.get());
    }
}
