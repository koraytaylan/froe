//! `XMLNSDocumentScannerImpl.scanStartElement` and `scanAttribute`, with
//! the namespace binding the scanner does itself when no DTD was seen, and
//! `scanEndElement`.

use std::collections::HashSet;

use super::chars;
use super::state::{Attr, ELEMENT_ATTRIBUTE_LIMIT, NameType, Parser, QName, XML_URI, XMLNS_URI};
use super::{Error, Result};

/// Attribute count threshold beyond which duplicate checks switch from a
/// linear scan to a `HashSet`.
const ATTRIBUTE_SET_THRESHOLD: usize = 32;

fn fatal<T>(key: &str) -> Result<T> {
    Err(Error::Fatal(key.to_owned()))
}

/// Checks that an attribute's `raw` name is not already present in
/// `attributes`, materializing a `HashSet` in `seen` once
/// `attributes.len()` exceeds [`ATTRIBUTE_SET_THRESHOLD`].
pub(super) fn check_unique_raw_attribute(
    attributes: &[Attr],
    seen: &mut Option<HashSet<String>>,
    raw: &str,
) -> Result<()> {
    if let Some(set) = seen {
        if !set.insert(raw.to_owned()) {
            return fatal("AttributeNotUnique");
        }
        return Ok(());
    }
    if attributes.len() <= ATTRIBUTE_SET_THRESHOLD {
        if attributes.iter().any(|attr| attr.name.raw == raw) {
            return fatal("AttributeNotUnique");
        }
        return Ok(());
    }
    let mut set: HashSet<String> = attributes
        .iter()
        .map(|attr| attr.name.raw.clone())
        .collect();
    if !set.insert(raw.to_owned()) {
        return fatal("AttributeNotUnique");
    }
    *seen = Some(set);
    Ok(())
}

impl Parser<'_, '_> {
    /// `XMLNSDocumentScannerImpl.scanStartElement()`: whether the element
    /// is empty.
    pub(super) fn scan_start_element(&mut self) -> Result<bool> {
        if self.xml11 {
            return self.scan_start_element11();
        }
        let Some(mut element) = self.scan_qname(NameType::ElementStart)? else {
            return fatal("ElementUnterminated");
        };
        self.element_qname = element.clone();
        if self.bind_namespaces {
            self.namespaces.push();
        }
        self.empty_element = false;
        self.attributes.clear();
        if !self.seek_close_of_start_tag()? {
            self.xmlns_declared = false;
            let mut seen_raw = None;
            loop {
                self.scan_attribute(&mut seen_raw)?;
                if self.attributes.len() > ELEMENT_ATTRIBUTE_LIMIT {
                    return fatal("ElementAttributeLimit");
                }
                if self.seek_close_of_start_tag()? {
                    break;
                }
            }
        }
        if self.bind_namespaces {
            self.bind_element(&mut element)?;
        }
        let attributes = std::mem::take(&mut self.attributes);
        if self.empty_element {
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
        Ok(self.empty_element)
    }

    /// The namespace binding at the end of `scanStartElement`.
    pub(super) fn bind_element(&mut self, element: &mut QName) -> Result<()> {
        if element.prefix.as_deref() == Some("xmlns") {
            return fatal("ElementXMLNSPrefix");
        }
        let prefix = element.prefix.clone().unwrap_or_default();
        element.uri = self.namespaces.uri(&prefix);
        if element.prefix.is_none() && element.uri.is_some() {
            element.prefix = Some(String::new());
        }
        if element.prefix.is_some() && element.uri.is_none() {
            return fatal("ElementPrefixUnbound");
        }
        for index in 0..self.attributes.len() {
            let name = &self.attributes[index].name;
            let prefix = name.prefix.clone().unwrap_or_default();
            let uri = self.namespaces.uri(&prefix);
            if name.uri.is_some() && name.uri == uri {
                continue;
            }
            if !prefix.is_empty() {
                if uri.is_none() {
                    return fatal("AttributePrefixUnbound");
                }
                self.attributes[index].name.uri = uri;
            }
        }
        let attributes = &self.attributes;
        if attributes.len() > ATTRIBUTE_SET_THRESHOLD {
            let mut seen: HashSet<(&str, Option<&str>)> = HashSet::with_capacity(attributes.len());
            for attr in attributes {
                if !seen.insert((attr.name.local.as_str(), attr.name.uri.as_deref())) {
                    return fatal("AttributeNotUnique");
                }
            }
        } else {
            for (i, first) in attributes.iter().enumerate() {
                for second in &attributes[i + 1..] {
                    if first.name.local == second.name.local && first.name.uri == second.name.uri {
                        return fatal("AttributeNotUnique");
                    }
                }
            }
        }
        Ok(())
    }

    /// `seekCloseOfStartTag()`.
    fn seek_close_of_start_tag(&mut self) -> Result<bool> {
        let saw_space = self.skip_spaces()?;
        let c = self.peek_char()?;
        if c == i32::from(b'>') {
            self.scan_char(None)?;
            return Ok(true);
        }
        if c == i32::from(b'/') {
            self.scan_char(None)?;
            if !self.skip_char(b'>', Some(NameType::ElementEnd))? {
                return fatal("ElementUnterminated");
            }
            self.empty_element = true;
            return Ok(true);
        }
        if !chars::is_name_start(c) || !saw_space {
            return fatal("ElementUnterminated");
        }
        Ok(false)
    }

    /// `XMLNSDocumentScannerImpl.scanAttribute(attributes)`.
    fn scan_attribute(&mut self, seen_raw: &mut Option<HashSet<String>>) -> Result<()> {
        let Some(mut name) = self.scan_qname(NameType::AttributeName)? else {
            return fatal("EqRequiredInAttribute");
        };
        self.skip_spaces()?;
        if !self.skip_char(b'=', Some(NameType::Attribute))? {
            return fatal("EqRequiredInAttribute");
        }
        self.skip_spaces()?;
        let check_entities = self.has_external_dtd && !self.standalone;
        let prefix = name.prefix.clone().unwrap_or_default();
        let is_ns_decl = self.bind_namespaces
            && (prefix == "xmlns" || (prefix.is_empty() && name.local == "xmlns"));
        let value = self.scan_attribute_value(check_entities, is_ns_decl)?;
        self.check_stax_namespace_uri(&prefix, &name.local, &value)?;
        if is_ns_decl {
            self.declare_namespace(&mut name, &prefix, &value)?;
        }
        if !self.bind_namespaces {
            check_unique_raw_attribute(&self.attributes, seen_raw, &name.raw)?;
        }
        if let Some(prefix) = &name.prefix {
            name.uri = self.namespaces.uri(prefix);
        }
        self.attributes.push(Attr {
            name,
            type_name: "CDATA",
            value,
            specified: true,
        });
        Ok(())
    }

    /// The namespace declaration checks of `scanAttribute`.
    fn declare_namespace(&mut self, name: &mut QName, prefix: &str, value: &[u16]) -> Result<()> {
        if value.len() > super::state::MAX_NAME_LIMIT {
            return fatal("MaxXMLNameLimit");
        }
        let uri = String::from_utf16_lossy(value);
        let local = name.local.clone();
        if prefix == "xmlns" && local == "xmlns" {
            return fatal("CantBindXMLNS");
        }
        if uri == XMLNS_URI {
            return fatal("CantBindXMLNS");
        }
        if local == "xml" {
            if uri != XML_URI {
                return fatal("CantBindXML");
            }
        } else if uri == XML_URI {
            return fatal("CantBindXML");
        }
        let declared_prefix = if local == "xmlns" {
            String::new()
        } else {
            local.clone()
        };
        if declared_prefix.is_empty() && local == "xmlns" {
            name.prefix = Some("xmlns".into());
        }
        if uri.is_empty() && local != "xmlns" {
            return fatal("EmptyPrefixedAttName");
        }
        if self.namespaces.in_current(&declared_prefix) {
            return fatal("AttributeNotUnique");
        }
        let declared = self
            .namespaces
            .declare(&declared_prefix, (!uri.is_empty()).then_some(uri));
        if !declared {
            if self.xmlns_declared {
                return fatal("AttributeNotUnique");
            }
            self.xmlns_declared = true;
        }
        Ok(())
    }

    /// `scanEndElement()`: the markup depth after it.
    pub(super) fn scan_end_element(&mut self) -> Result<i32> {
        let Some(element) = self.elements.pop() else {
            return Err(Error::Runtime(
                "ArrayIndexOutOfBoundsException: an end tag with no open element".into(),
            ));
        };
        if !self.skip_string(&element.raw)? {
            return fatal("ETagRequired");
        }
        self.skip_spaces()?;
        if !self.skip_char(b'>', Some(NameType::ElementEnd))? {
            return fatal("ETagUnterminated");
        }
        self.markup_depth -= 2;
        let floor = self
            .entity_markup
            .get(self.entity_depth.wrapping_sub(1))
            .copied()
            .unwrap_or(0);
        if self.markup_depth < floor {
            return fatal("ElementEntityMismatch");
        }
        self.emit_end_element(&element)?;
        Ok(self.markup_depth)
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
    fn xml10_ten_thousand_bound_attributes_parse_and_reject_duplicate_ns_pair() {
        let mut ok_doc =
            String::from(r#"<?xml version="1.0" encoding="UTF-8"?><r xmlns:p="urn:t"><c"#);
        for i in 0..10_000 {
            let _ = write!(ok_doc, r#" p:a{i}="0""#);
        }
        ok_doc.push_str("/></r>");
        assert_eq!(parse_attrs(&ok_doc), Ok(10_000));

        let mut dup_doc = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?><r xmlns:p="urn:t" xmlns:q="urn:t"><c"#,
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
    fn xml10_ten_thousand_unbound_attributes_parse_and_reject_duplicate_raw() {
        let mut ok_doc = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE r><r"#);
        for i in 0..10_000 {
            let _ = write!(ok_doc, r#" a{i}="0""#);
        }
        ok_doc.push_str("/>");
        assert_eq!(parse_attrs(&ok_doc), Ok(10_000));

        let mut dup_doc = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE r><r"#);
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
