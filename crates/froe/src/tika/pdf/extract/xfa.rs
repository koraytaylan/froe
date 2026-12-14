//! Tika 1.28.5's `XFAExtractor`, as `extractAcroForm` runs it when the
//! `AcroForm` has an `/XFA` entry: `PDXFAResource.getBytes()` (the
//! streams at odd indices of an array, concatenated, or the one stream)
//! read by the `StAX` reader `ParseContext.getXMLInputFactory()` makes —
//! the JDK's SJSXP, in `crate::tika::xml::sax::parse_stax`.
//!
//! The extractor opens `<div class="xfa_content">`, writes the text of
//! `speak`, `text`, `contents-richtext`, `toolTip` and `exData` elements
//! as paragraphs (one per inner `</p>`, then the rest unless it is blank),
//! collects the template's `field` names and tooltips and the values under
//! `xfa:data` by local name, and at the end of the document writes each
//! field as `name: value` in a list. An `XMLStreamException` leaves what was
//! written (and the `div` open); Tika records it and goes on with the
//! `AcroForm`'s fields.

use std::collections::HashMap;

use super::Extraction;
use super::strings::java_trim;
use crate::tika::pdf::cos::{Object, PdfError, PdfResult};
use crate::tika::pdf::filter::{MAXIMUM_DECODED, decode_stream};
use crate::tika::sink::{Document, Step};
use crate::tika::xml::sax::{self, Attribute, ContentHandler};

/// `XFA_DATA_NS`.
const XFA_DATA_NS: &str = "http://www.xfa.org/schema/xfa-data/1.0/";
/// The literal of `XFA_TEMPLATE_ANY_VERSION`, `^http://www.xfa.org/schema/xfa-template`,
/// whose dots match any character but a line terminator.
const XFA_TEMPLATE: &str = "http://www.xfa.org/schema/xfa-template";

/// `xfaTemplateMatcher.reset(uri).find()`.
fn is_template(uri: &str) -> bool {
    let mut characters = uri.chars();
    XFA_TEMPLATE.chars().all(|expected| {
        characters.next().is_some_and(|found| {
            if expected == '.' {
                !matches!(found, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
            } else {
                found == expected
            }
        })
    })
}

/// `TEXT_PATTERN`: `^(speak|text|contents-richtext|toolTip|exData)$`.
fn is_text(local_name: &str) -> bool {
    matches!(
        local_name,
        "speak" | "text" | "contents-richtext" | "toolTip" | "exData"
    )
}

/// A `QName`: equal by namespace and local name.
#[derive(Clone, PartialEq, Eq)]
struct Name {
    /// The namespace URI.
    uri: String,
    /// The local part.
    local: String,
}

/// Where the extractor's nested loops are.
enum State {
    /// `extract`'s loop.
    Top,
    /// `scrapeTextUntil(reader, xhtml, name)`.
    Text(Name, Vec<u16>),
    /// `handleField`: the name and the tooltip so far.
    Field(String, Vec<u16>),
    /// `scrapeTextUntil(reader, name)` for a field's tooltip.
    ToolTip(String, Name, Vec<u16>),
    /// `loadData`.
    Data(Vec<u16>),
}

/// The extractor as a handler of the reader's events.
struct Extractor<'a, 'm> {
    /// The XHTML handler.
    document: &'a mut Document<'m>,
    /// The current loop.
    state: State,
    /// `namedFields`: names and tooltips in first-insertion order.
    fields: Vec<(String, Vec<u16>)>,
    /// Index of each field name in `fields` for O(1) updates.
    field_index: HashMap<String, usize>,
    /// `pdfObjRToValues`.
    values: HashMap<String, Vec<u16>>,
}

impl Extractor<'_, '_> {
    /// `xhtml.element("p", text)`.
    fn paragraph(&mut self, text: &[u16]) -> Step {
        self.document.start("p")?;
        if !text.is_empty() {
            self.document.characters(text)?;
        }
        self.document.end("p")
    }

    /// `namedFields.put(name, field)`.
    fn put_field(&mut self, name: String, tool_tip: Vec<u16>) {
        if let Some(&index) = self.field_index.get(&name) {
            self.fields[index].1 = tool_tip;
        } else {
            let index = self.fields.len();
            self.field_index.insert(name.clone(), index);
            self.fields.push((name, tool_tip));
        }
    }

    /// The fields and values once the document ended.
    fn finish(&mut self) -> Step {
        if self.fields.is_empty() {
            return self.document.end("div");
        }
        self.field_index.clear();
        self.document.start_with_class("div", Some("xfa_form"))?;
        self.document.start("ol")?;
        for (name, tool_tip) in std::mem::take(&mut self.fields) {
            let tip = String::from_utf16_lossy(&tool_tip);
            let mut line: Vec<u16> = if java_trim(&tip).is_empty() {
                name.encode_utf16().collect()
            } else {
                tool_tip
            };
            line.extend(": ".encode_utf16());
            if let Some(value) = self.values.get(&name) {
                line.extend_from_slice(value);
            }
            self.document.start("li")?;
            self.document.characters(&line)?;
            self.document.end("li")?;
        }
        self.document.end("ol")?;
        self.document.end("div")?;
        self.document.end("div")
    }
}

/// `String.trim().length() > 0` over UTF-16 units.
fn is_blank(units: &[u16]) -> bool {
    units.iter().all(|&unit| unit <= 0x20)
}

impl ContentHandler for Extractor<'_, '_> {
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        _qname: &str,
        attributes: &[Attribute],
    ) -> Step {
        let name = Name {
            uri: uri.to_owned(),
            local: local_name.to_owned(),
        };
        match &mut self.state {
            State::Top => {
                if is_template(uri) && local_name == "field" {
                    // `findFirstAttributeValue(reader, "name")`: "" when absent.
                    let field = attributes
                        .iter()
                        .find(|attribute| attribute.local_name == "name")
                        .map(|attribute| String::from_utf16_lossy(&attribute.value))
                        .unwrap_or_default();
                    self.state = State::Field(field, Vec::new());
                } else if uri == XFA_DATA_NS && local_name == "data" {
                    self.state = State::Data(Vec::new());
                } else if is_text(local_name) {
                    self.state = State::Text(name, Vec::new());
                }
            }
            State::Field(field, tool_tip) if local_name == "toolTip" => {
                let (field, tool_tip) = (std::mem::take(field), std::mem::take(tool_tip));
                drop(tool_tip);
                self.state = State::ToolTip(field, name, Vec::new());
            }
            _ => {}
        }
        Ok(())
    }

    fn end_element(&mut self, uri: &str, local_name: &str, _qname: &str) -> Step {
        let name = Name {
            uri: uri.to_owned(),
            local: local_name.to_owned(),
        };
        match std::mem::replace(&mut self.state, State::Top) {
            State::Top => {}
            State::Text(end, mut buffer) => {
                if name == end {
                    if !is_blank(&buffer) {
                        self.paragraph(&buffer)?;
                    }
                } else {
                    if local_name == "p" {
                        self.paragraph(&buffer)?;
                        buffer.clear();
                    }
                    self.state = State::Text(end, buffer);
                }
            }
            State::ToolTip(field, end, mut buffer) => {
                if name == end {
                    self.state = State::Field(field, buffer);
                } else {
                    if local_name == "p" {
                        buffer.push(u16::from(b'\n'));
                    }
                    self.state = State::ToolTip(field, end, buffer);
                }
            }
            State::Field(field, tool_tip) => {
                if is_template(uri) && local_name == "field" {
                    self.put_field(field, tool_tip);
                } else {
                    self.state = State::Field(field, tool_tip);
                }
            }
            State::Data(mut buffer) => {
                if !buffer.is_empty() {
                    self.values
                        .insert(local_name.to_owned(), std::mem::take(&mut buffer));
                }
                if !(uri == XFA_DATA_NS && local_name == "data") {
                    self.state = State::Data(buffer);
                }
            }
        }
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        match &mut self.state {
            State::Text(_, buffer) | State::ToolTip(_, _, buffer) | State::Data(buffer) => {
                buffer.extend_from_slice(units);
            }
            State::Top | State::Field(..) => {}
        }
        Ok(())
    }

    fn end_document(&mut self) -> Step {
        self.finish()
    }
}

impl Extraction<'_, '_, '_> {
    /// The XFA part of `extractAcroForm`: whether the `AcroForm`'s fields
    /// are still to be written.
    pub(super) fn extract_xfa(&mut self, xfa: &Object) -> PdfResult<bool> {
        let bytes = match self.xfa_bytes(xfa) {
            Ok(bytes) => bytes,
            Err(PdfError::Io(message)) => {
                super::embedded::record_stream_exception(self.document, &message)?;
                return Ok(true);
            }
            Err(other) => return Err(other),
        };
        self.start_with_class("div", "xfa_content")?;
        let mut extractor = Extractor {
            document: self.document,
            state: State::Top,
            fields: Vec::new(),
            field_index: HashMap::new(),
            values: HashMap::new(),
        };
        match sax::parse_stax(&bytes, &mut extractor) {
            Ok(()) => Ok(false),
            Err(error) => {
                super::xmp::record(self.document.metadata, error)?;
                Ok(true)
            }
        }
    }

    /// `PDXFAResource.getBytes()`.
    fn xfa_bytes(&self, xfa: &Object) -> PdfResult<Vec<u8>> {
        let objects = self.pdf.objects;
        let mut bytes = Vec::new();
        match xfa {
            Object::Array(items) => {
                for item in items.iter().skip(1).step_by(2) {
                    if let Object::Stream(stream) = objects.resolve(item)? {
                        let decoded = decode_stream(&stream, objects)?;
                        if bytes
                            .len()
                            .checked_add(decoded.len())
                            .is_none_or(|total| total > MAXIMUM_DECODED)
                        {
                            return Err(PdfError::Undecidable(
                                crate::tika::Undecidable::Heap,
                                format!("decoded XFA streams beyond {MAXIMUM_DECODED} bytes"),
                            ));
                        }
                        bytes.extend(decoded);
                    }
                }
            }
            Object::Stream(stream) => bytes = decode_stream(stream, objects)?,
            _ => {}
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_namespaces_match_as_tikas_pattern_does() {
        assert!(is_template("http://www.xfa.org/schema/xfa-template/3.3/"));
        assert!(is_template("http://wwwXxfa.org/schema/xfa-template"));
        assert!(!is_template("http://www\nxfa.org/schema/xfa-template"));
        assert!(!is_template("xhttp://www.xfa.org/schema/xfa-template"));
        assert!(!is_template("http://www.xfa.org/schema/xfa-templat"));
    }

    #[test]
    fn repeated_indirect_xfa_streams_hit_heap_limit() {
        use std::rc::Rc;

        use crate::tika::JavaCharsets;
        use crate::tika::metadata::Metadata;
        use crate::tika::pdf::cos::{Dictionary, ObjectKey, Objects, Stream};
        use crate::tika::pdf::extract::Pdf;
        use crate::tika::sink::Document;

        struct NoCharsets;
        impl JavaCharsets for NoCharsets {
            fn decode(&self, _: &str, _: &[u8]) -> Option<Vec<u16>> {
                None
            }
        }

        let payload = vec![b' '; 4 * 1024 * 1024];
        let mut stream_dict = Dictionary::new();
        stream_dict.set(
            "Length",
            Object::Integer(i64::try_from(payload.len()).unwrap()),
        );
        let stream = Stream {
            dictionary: stream_dict,
            data: Rc::from(payload),
        };
        let stream_key = ObjectKey {
            number: 10,
            generation: 0,
        };
        let mut pages = Dictionary::new();
        pages.set("Type", Object::Name(Rc::from("Pages")));
        pages.set("Count", Object::Integer(1));
        let mut catalog = Dictionary::new();
        catalog.set(
            "Pages",
            Object::Reference(ObjectKey {
                number: 2,
                generation: 0,
            }),
        );
        let mut table = HashMap::new();
        table.insert(
            ObjectKey {
                number: 1,
                generation: 0,
            },
            Ok(Object::Dictionary(Rc::new(catalog))),
        );
        table.insert(
            ObjectKey {
                number: 2,
                generation: 0,
            },
            Ok(Object::Dictionary(Rc::new(pages))),
        );
        table.insert(stream_key, Ok(Object::Stream(Rc::new(stream))));
        let objects = Objects { table };
        let mut trailer = Dictionary::new();
        trailer.set(
            "Root",
            Object::Reference(ObjectKey {
                number: 1,
                generation: 0,
            }),
        );
        let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = crate::tika::Options {
            write_limit: None,
            charsets: &NoCharsets,
        };
        let mut extraction = Extraction::new(&pdf, &mut document, None, options);
        let mut items = Vec::with_capacity(130);
        for i in 0..65 {
            items.push(Object::String(Rc::from(format!("f{i}").as_bytes())));
            items.push(Object::Reference(stream_key));
        }
        let xfa = Object::Array(Rc::new(items));
        assert!(matches!(
            extraction.extract_xfa(&xfa),
            Err(PdfError::Undecidable(crate::tika::Undecidable::Heap, _))
        ));
    }

    #[test]
    fn xfa_50k_fields_preserves_first_insertion_order_and_replaces_tooltips() {
        use std::fmt::Write as _;

        use crate::tika::metadata::Metadata;
        use crate::tika::sink::Document;

        const COUNT: usize = 50_000;
        let mut xml = String::from(
            r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/" xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">"#,
        );
        for i in 0..COUNT {
            let _ = write!(
                xml,
                r#"<field name="f{i}"><toolTip>tip{i}</toolTip></field>"#
            );
        }
        // Re-encounter earlier fields at the end: order must remain at first
        // insertion and tooltips must be replaced.
        xml.push_str(r#"<field name="f0"><toolTip>replaced0</toolTip></field>"#);
        xml.push_str(r#"<field name="f25000"><toolTip>replaced25000</toolTip></field>"#);
        xml.push_str(
            "</template><xfa:datasets><xfa:data><f0>val0</f0><f25000>val25000</f25000></xfa:data></xfa:datasets></xdp:xdp>",
        );

        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        document
            .start_with_class("div", Some("xfa_content"))
            .unwrap();
        let mut extractor = Extractor {
            document: &mut document,
            state: State::Top,
            fields: Vec::new(),
            field_index: HashMap::new(),
            values: HashMap::new(),
        };
        sax::parse_stax(xml.as_bytes(), &mut extractor).unwrap();
        let output = document
            .finish(Ok(()))
            .unwrap()
            .to_rust_string()
            .expect("valid UTF-16");

        let lines: Vec<&str> = output
            .lines()
            .map(|line| line.trim_start_matches('\t'))
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(lines.len(), COUNT);
        assert_eq!(lines[0], "replaced0: val0");
        assert_eq!(lines[1], "tip1: ");
        assert_eq!(lines[25_000], "replaced25000: val25000");
        assert_eq!(lines[49_999], "tip49999: ");
    }
}
