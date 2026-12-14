//! What the XML 1.1 document scanners (`XML11DocumentScannerImpl`,
//! `XML11NSDocumentScannerImpl`) and `XML11DTDScannerImpl` change: the
//! character tests their `isInvalid`-family overrides answer, attribute
//! value scanning and normalization, and start tags with their attributes
//! (added before the value is scanned, and with fewer namespace checks:
//! XML 1.1 may undeclare a prefix).

use std::collections::HashSet;

use super::chars;
use super::chars11;
use super::element::check_unique_raw_attribute;
use super::state::{Attr, ELEMENT_ATTRIBUTE_LIMIT, NameType, Parser, XML_URI, XMLNS_URI};
use super::{Error, Result};

fn fatal<T>(key: &str) -> Result<T> {
    Err(Error::Fatal(key.to_owned()))
}

impl Parser<'_, '_> {
    /// The scanner's `isInvalid(c)`.
    pub(super) fn is_invalid_char(&self, c: i32) -> bool {
        if self.xml11 {
            !chars11::is_valid(c)
        } else {
            chars::is_invalid(c)
        }
    }

    /// The scanner's `isInvalidLiteral(c)`.
    pub(super) fn is_invalid_literal(&self, c: i32) -> bool {
        if self.xml11 {
            !chars11::is_valid_literal(c)
        } else {
            chars::is_invalid(c)
        }
    }

    /// The scanner's `isValidNameStartChar(c) ||
    /// isValidNameStartHighSurrogate(c)`.
    pub(super) fn is_name_start_or_high_surrogate(&self, c: i32) -> bool {
        if self.xml11 {
            chars11::is_name_start(c) || chars11::is_name_high_surrogate(c)
        } else {
            chars::is_name_start(c)
        }
    }

    /// `XML11DTDScannerImpl.normalizeWhitespace(value)`: every XML space
    /// becomes a space.
    pub(super) fn normalize_all_whitespace(value: &mut [u16], from: usize) {
        for c in value.iter_mut().skip(from) {
            if chars::is_space(i32::from(*c)) {
                *c = u16::from(b' ');
            }
        }
    }

    /// `XML11DocumentScannerImpl.scanAttributeValue(value, nonNormalized,
    /// atName, checkEntities, eleName, isNSURI)`.
    pub(super) fn scan_attribute_value11(
        &mut self,
        check_entities: bool,
        is_ns_uri: bool,
    ) -> Result<Vec<u16>> {
        let quote = self.peek_char()?;
        if quote != i32::from(b'\'') && quote != i32::from(b'"') {
            return fatal("OpenQuoteExpected");
        }
        self.scan_char(Some(NameType::Attribute))?;
        let entity_depth = self.entity_depth;
        let (mut value, mut c, _) = self.scan_literal(quote, is_ns_uri)?;
        let mut from = 0;
        if c == quote {
            // `isUnchangedByNormalization(value)`.
            match value.iter().position(|&c| chars::is_space(i32::from(c))) {
                None => {
                    if self.scan_char(Some(NameType::Attribute))? != quote {
                        return fatal("CloseQuoteExpected");
                    }
                    return Ok(value);
                }
                Some(index) => from = index,
            }
        }
        Self::normalize_all_whitespace(&mut value, from);
        if c != quote {
            self.scanning_attribute = true;
            let mut buffer = Vec::new();
            loop {
                buffer.extend_from_slice(&value);
                if c == i32::from(b'&') {
                    self.attribute_reference11(check_entities, &mut buffer)?;
                } else if c == i32::from(b'<') {
                    return fatal("LessthanInAttValue");
                } else if c == i32::from(b'%') || c == i32::from(b']') {
                    self.scan_char(None)?;
                    buffer.push(c as u16);
                } else if c != -1 && chars::is_high_surrogate(c) {
                    let mut pair = Vec::new();
                    if self.scan_surrogates(&mut pair)? {
                        buffer.extend_from_slice(&pair);
                    }
                } else if c != -1 && self.is_invalid_literal(c) {
                    return fatal("InvalidCharInAttValue");
                }
                (value, c, _) = self.scan_literal(quote, is_ns_uri)?;
                Self::normalize_all_whitespace(&mut value, 0);
                if c == quote && entity_depth == self.entity_depth {
                    break;
                }
            }
            buffer.extend_from_slice(&value);
            value = buffer;
            self.scanning_attribute = false;
        }
        if self.scan_char(None)? != quote {
            return fatal("CloseQuoteExpected");
        }
        Ok(value)
    }

    /// A reference in an XML 1.1 attribute value, after its `&`.
    fn attribute_reference11(&mut self, check_entities: bool, buffer: &mut Vec<u16>) -> Result<()> {
        self.skip_char(b'&', Some(NameType::Reference))?;
        if self.skip_char(b'#', Some(NameType::Reference))? {
            self.scan_char_reference_value(buffer)?;
            return Ok(());
        }
        let Some(name) = self.scan_name(NameType::Reference)? else {
            return fatal("NameRequiredInReference");
        };
        if !self.skip_char(b';', Some(NameType::Reference))? {
            return fatal("SemicolonRequiredInReference");
        }
        if self.resolve_character(&name, buffer)? {
            let entity = self.cur()?.name.clone();
            return self.check_declared_entity_limit(false, &entity, 1);
        }
        // `fEntityManager.isExternalEntity` and `isDeclaredEntity` look in
        // the entity manager's own map, which the DTD never fills: every
        // other reference is undeclared here.
        if !check_entities {
            return fatal("EntityNotDeclared");
        }
        self.start_entity(true, &name, true)
    }

    /// `XML11NSDocumentScannerImpl.scanStartElement()`: whether the
    /// element is empty.
    pub(super) fn scan_start_element11(&mut self) -> Result<bool> {
        let Some(mut element) = self.scan_qname(NameType::ElementStart)? else {
            return fatal("ElementUnterminated");
        };
        self.element_qname = element.clone();
        if self.bind_namespaces {
            self.namespaces.push();
        }
        let mut empty = false;
        self.attributes.clear();
        let mut seen_raw = None;
        loop {
            let saw_space = self.skip_spaces()?;
            let c = self.peek_char()?;
            if c == i32::from(b'>') {
                self.scan_char(None)?;
                break;
            }
            if c == i32::from(b'/') {
                self.scan_char(None)?;
                if !self.skip_char(b'>', None)? {
                    return fatal("ElementUnterminated");
                }
                empty = true;
                break;
            }
            if !saw_space || (!chars11::is_name_start(c) && !chars11::is_name_high_surrogate(c)) {
                return fatal("ElementUnterminated");
            }
            self.scan_attribute11(&mut seen_raw)?;
            if self.attributes.len() > ELEMENT_ATTRIBUTE_LIMIT {
                return fatal("ElementAttributeLimit");
            }
        }
        if self.bind_namespaces {
            self.bind_element(&mut element)?;
        }
        let attributes = std::mem::take(&mut self.attributes);
        if empty {
            self.markup_depth -= 1;
            let floor = self
                .entity_markup
                .get(self.entity_depth.wrapping_sub(1))
                .copied()
                .unwrap_or(0);
            if self.markup_depth < floor {
                return fatal("ElementEntityMismatch");
            }
            self.emit_start_element(&element, attributes, true)?;
        } else {
            self.elements.push(element.clone());
            self.emit_start_element(&element, attributes, false)?;
        }
        Ok(empty)
    }

    /// `XML11NSDocumentScannerImpl.scanAttribute(attributes)`.
    fn scan_attribute11(&mut self, seen_raw: &mut Option<HashSet<String>>) -> Result<()> {
        let Some(mut name) = self.scan_qname(NameType::AttributeName)? else {
            return fatal("EqRequiredInAttribute");
        };
        self.skip_spaces()?;
        if !self.skip_char(b'=', Some(NameType::Attribute))? {
            return fatal("EqRequiredInAttribute");
        }
        self.skip_spaces()?;
        if !self.bind_namespaces {
            check_unique_raw_attribute(&self.attributes, seen_raw, &name.raw)?;
        }
        let check_entities = self.has_external_dtd && !self.standalone;
        let prefix = name.prefix.clone().unwrap_or_default();
        let is_ns_decl = self.bind_namespaces
            && (prefix == "xmlns" || (prefix.is_empty() && name.local == "xmlns"));
        let value = self.scan_attribute_value11(check_entities, is_ns_decl)?;
        self.check_stax_namespace_uri(&prefix, &name.local, &value)?;
        if self.bind_namespaces {
            if is_ns_decl {
                if value.len() > super::state::MAX_NAME_LIMIT {
                    return fatal("MaxXMLNameLimit");
                }
                let uri = String::from_utf16_lossy(&value);
                if prefix == "xmlns" && name.local == "xmlns" {
                    return fatal("CantBindXMLNS");
                }
                if uri == XMLNS_URI {
                    return fatal("CantBindXMLNS");
                }
                if name.local == "xml" {
                    if uri != XML_URI {
                        return fatal("CantBindXML");
                    }
                } else if uri == XML_URI {
                    return fatal("CantBindXML");
                }
                let declared = if name.local == "xmlns" {
                    String::new()
                } else {
                    name.local.clone()
                };
                self.namespaces
                    .declare(&declared, (!uri.is_empty()).then_some(uri));
                name.uri = self.namespaces.uri("xmlns");
            } else if let Some(prefix) = &name.prefix {
                name.uri = self.namespaces.uri(prefix);
            }
        }
        self.attributes.push(Attr {
            name,
            type_name: "CDATA",
            value,
            specified: true,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use crate::java_charset::JdkCharsets;
    use crate::tika::sink::Step;
    use crate::tika::xml::sax::{self, Attribute, ContentHandler, SaxError};

    struct AttrCounter {
        count: usize,
    }

    impl ContentHandler for AttrCounter {
        fn start_element(
            &mut self,
            _uri: &str,
            _local_name: &str,
            _qname: &str,
            attributes: &[Attribute],
        ) -> Step {
            self.count += attributes.len();
            Ok(())
        }

        fn end_element(&mut self, _uri: &str, _local_name: &str, _qname: &str) -> Step {
            Ok(())
        }

        fn characters(&mut self, _units: &[u16]) -> Step {
            Ok(())
        }
    }

    fn parse_attrs(xml: &str) -> Result<usize, SaxError> {
        let mut handler = AttrCounter { count: 0 };
        sax::parse(xml.as_bytes(), &mut handler, &JdkCharsets)?;
        Ok(handler.count)
    }

    #[test]
    fn xml11_ten_thousand_bound_attributes_parse_and_reject_duplicate_ns_pair() {
        let mut ok_doc =
            String::from(r#"<?xml version="1.1" encoding="UTF-8"?><r xmlns:p="urn:t"><c"#);
        for i in 0..10_000 {
            let _ = write!(ok_doc, r#" p:a{i}="0""#);
        }
        ok_doc.push_str("/></r>");
        assert_eq!(parse_attrs(&ok_doc), Ok(10_000));

        let mut dup_doc = String::from(
            r#"<?xml version="1.1" encoding="UTF-8"?><r xmlns:p="urn:t" xmlns:q="urn:t"><c"#,
        );
        for i in 0..9_999 {
            let _ = write!(dup_doc, r#" p:a{i}="0""#);
        }
        dup_doc.push_str(r#" q:a0="dup"/></r>"#);
        let err = parse_attrs(&dup_doc).expect_err("duplicate (local, uri) must fail");
        assert!(
            matches!(err, SaxError::Parse(ref msg) if msg == "AttributeNotUnique"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn xml11_ten_thousand_unbound_attributes_parse_and_reject_duplicate_raw() {
        let mut ok_doc = String::from(r#"<?xml version="1.1" encoding="UTF-8"?><!DOCTYPE r><r"#);
        for i in 0..10_000 {
            let _ = write!(ok_doc, r#" a{i}="0""#);
        }
        ok_doc.push_str("/>");
        assert_eq!(parse_attrs(&ok_doc), Ok(10_000));

        let mut dup_doc = String::from(r#"<?xml version="1.1" encoding="UTF-8"?><!DOCTYPE r><r"#);
        for i in 0..9_999 {
            let _ = write!(dup_doc, r#" a{i}="0""#);
        }
        dup_doc.push_str(r#" a0="dup"/>"#);
        let err = parse_attrs(&dup_doc).expect_err("duplicate raw attribute must fail");
        assert!(
            matches!(err, SaxError::Parse(ref msg) if msg == "AttributeNotUnique"),
            "unexpected error: {err:?}"
        );
    }
}
