//! The end of the pipeline: `XMLDTDValidator` and `XMLNSDTDValidator`
//! (only when the document has a `DOCTYPE`; otherwise the scanner binds
//! namespaces itself) and `AbstractSAXParser`, which calls the
//! `ContentHandler`.

use std::collections::HashSet;

use super::chars;
use super::sax::Attribute;
use super::state::{
    Attr, ELEMENT_ATTRIBUTE_LIMIT, ElementDecl, Parser, QName, TYPE_CHILDREN, XMLNS_URI,
};
use super::{Error, Result};

fn fatal<T>(key: &str) -> Result<T> {
    Err(Error::Fatal(key.to_owned()))
}

impl Parser<'_, '_> {
    /// `startElement` or `emptyElement` from the scanner.
    pub(super) fn emit_start_element(
        &mut self,
        element: &QName,
        mut attributes: Vec<Attr>,
        empty: bool,
    ) -> Result<()> {
        let mut element = element.clone();
        if self.grammar.is_some() {
            self.validator_start(&mut element, &mut attributes)?;
        }
        self.sax_start_element(&element, attributes)?;
        if empty {
            self.sax_end_element(&element)?;
            if self.grammar.is_some() {
                self.validator_end();
            }
        }
        Ok(())
    }

    /// `endElement` from the scanner.
    pub(super) fn emit_end_element(&mut self, element: &QName) -> Result<()> {
        if self.grammar.is_some() {
            let mut element = self
                .validator
                .last()
                .map_or_else(|| element.clone(), |(raw, _)| raw.clone());
            let prefix = element.prefix.clone().unwrap_or_default();
            element.uri = self.namespaces.uri(&prefix);
            if element.uri.is_some() {
                element.prefix = Some(prefix);
            }
            self.sax_end_element(&element)?;
            self.validator_end();
            return Ok(());
        }
        self.sax_end_element(element)
    }

    /// `characters` from the scanner.
    pub(super) fn emit_characters(&mut self, text: &[u16]) -> Result<()> {
        if self.grammar.is_some() {
            let all_space = text.iter().all(|c| chars::is_space(i32::from(*c)));
            if self.in_element_content && all_space && !self.in_cdata_section {
                return self
                    .handler
                    .ignorable_whitespace(text)
                    .map_err(Error::Handler);
            }
        }
        if text.is_empty() {
            return Ok(());
        }
        self.handler.characters(text).map_err(Error::Handler)
    }

    /// `XMLDTDValidator.handleStartElement` and
    /// `XMLNSDTDValidator.startNamespaceScope`.
    fn validator_start(&mut self, element: &mut QName, attributes: &mut Vec<Attr>) -> Result<()> {
        let kind = if let Some(declaration) = self
            .grammar
            .as_ref()
            .and_then(|grammar| grammar.get(&element.raw))
        {
            add_defaults(attributes, declaration)?;
            declaration.kind
        } else {
            -1
        };
        self.in_element_content = kind == TYPE_CHILDREN;
        self.validator.push((element.clone(), kind));

        self.namespaces.push();
        if element.prefix.as_deref() == Some("xmlns") {
            return fatal("ElementXMLNSPrefix");
        }
        for attribute in attributes.iter() {
            let local = attribute.name.local.as_str();
            let prefix = attribute.name.prefix.as_deref().unwrap_or("");
            if prefix != "xmlns" && !(prefix.is_empty() && local == "xmlns") {
                continue;
            }
            let uri = String::from_utf16_lossy(&attribute.value);
            if prefix == "xmlns" && local == "xmlns" {
                return fatal("CantBindXMLNS");
            }
            if uri == XMLNS_URI {
                return fatal("CantBindXMLNS");
            }
            if local == "xml" {
                if uri != super::state::XML_URI {
                    return fatal("CantBindXML");
                }
            } else if uri == super::state::XML_URI {
                return fatal("CantBindXML");
            }
            let declared = if local == "xmlns" { "" } else { local };
            if uri.is_empty() && local != "xmlns" && !self.xml11 {
                return fatal("EmptyPrefixedAttName");
            }
            let declared = declared.to_owned();
            self.namespaces
                .declare(&declared, (!uri.is_empty()).then_some(uri));
        }
        let prefix = element.prefix.clone().unwrap_or_default();
        element.uri = self.namespaces.uri(&prefix);
        if element.prefix.is_none() && element.uri.is_some() {
            element.prefix = Some(String::new());
        }
        if element.prefix.is_some() && element.uri.is_none() {
            return fatal("ElementPrefixUnbound");
        }
        for attribute in attributes.iter_mut() {
            let prefix = attribute.name.prefix.clone().unwrap_or_default();
            if attribute.name.raw == "xmlns" {
                attribute.name.uri = self.namespaces.uri("xmlns");
            } else if !prefix.is_empty() {
                attribute.name.uri = self.namespaces.uri(&prefix);
                if attribute.name.uri.is_none() {
                    return fatal("AttributePrefixUnbound");
                }
            }
        }
        let mut seen_ns_attrs: HashSet<(&str, &str)> = HashSet::new();
        for attribute in attributes.iter() {
            let Some(uri) = attribute.name.uri.as_deref() else {
                continue;
            };
            if uri == XMLNS_URI {
                continue;
            }
            if !seen_ns_attrs.insert((uri, attribute.name.local.as_str())) {
                return fatal("AttributeNSNotUnique");
            }
        }
        Ok(())
    }

    /// `XMLDTDValidator.handleEndElement`'s bookkeeping and the context
    /// pop of `endNamespaceScope`.
    fn validator_end(&mut self) {
        self.namespaces.pop();
        self.validator.pop();
        self.in_element_content = self
            .validator
            .last()
            .is_some_and(|(_, kind)| *kind == TYPE_CHILDREN);
    }

    /// `AbstractSAXParser.startElement`.
    fn sax_start_element(&mut self, element: &QName, attributes: Vec<Attr>) -> Result<()> {
        for (prefix, uri) in self.namespaces.declared() {
            self.handler
                .start_prefix_mapping(&prefix, uri.as_deref().unwrap_or(""))
                .map_err(Error::Handler)?;
        }
        let attributes: Vec<Attribute> = attributes
            .into_iter()
            .filter(|attr| attr.name.prefix.as_deref() != Some("xmlns") && attr.name.raw != "xmlns")
            .map(|attr| Attribute {
                uri: attr.name.uri.unwrap_or_default(),
                local_name: attr.name.local,
                qname: attr.name.raw,
                value: attr.value,
            })
            .collect();
        self.handler
            .start_element(
                element.uri.as_deref().unwrap_or(""),
                &element.local,
                &element.raw,
                &attributes,
            )
            .map_err(Error::Handler)
    }

    /// `AbstractSAXParser.endElement`.
    fn sax_end_element(&mut self, element: &QName) -> Result<()> {
        self.handler
            .end_element(
                element.uri.as_deref().unwrap_or(""),
                &element.local,
                &element.raw,
            )
            .map_err(Error::Handler)?;
        for (prefix, _) in self.namespaces.declared() {
            self.handler
                .end_prefix_mapping(&prefix)
                .map_err(Error::Handler)?;
        }
        Ok(())
    }
}

/// `addDTDDefaultAttrsAndValidate` without validation: the defaulted
/// attributes, and the normalization of specified non-CDATA values.
fn add_defaults(attributes: &mut Vec<Attr>, declaration: &ElementDecl) -> Result<()> {
    if declaration.attributes.is_empty() {
        return Ok(());
    }
    for attribute in attributes.iter_mut() {
        let Some(&index) = declaration.attribute_index.get(&attribute.name.raw) else {
            continue;
        };
        let decl = &declaration.attributes[index];
        attribute.type_name = decl.type_name;
        if attribute.specified && decl.type_name != "CDATA" {
            attribute.value = normalize_attr_value(&attribute.value);
        }
    }
    let present: HashSet<&str> = attributes
        .iter()
        .map(|attr| attr.name.raw.as_str())
        .collect();
    let mut defaults = Vec::new();
    for decl in &declaration.attributes {
        if decl.required {
            continue;
        }
        let Some(default) = &decl.default else {
            continue;
        };
        if present.contains(decl.name.as_str()) {
            continue;
        }
        if attributes.len() + defaults.len() >= ELEMENT_ATTRIBUTE_LIMIT {
            return fatal("ElementAttributeLimit");
        }
        let (prefix, local) = match decl.name.split_once(':') {
            Some((prefix, local)) => (Some(prefix.to_owned()), local.to_owned()),
            None => (None, decl.name.clone()),
        };
        defaults.push(Attr {
            name: QName {
                prefix,
                local,
                raw: decl.name.clone(),
                uri: None,
            },
            type_name: decl.type_name,
            value: default.clone(),
            specified: false,
        });
    }
    attributes.extend(defaults);
    Ok(())
}

/// `XMLDTDValidator.normalizeAttrValue`.
fn normalize_attr_value(value: &[u16]) -> Vec<u16> {
    let space = u16::from(b' ');
    let mut leading_space = true;
    let mut space_start = false;
    let mut reading_non_space = false;
    let mut buffer = Vec::with_capacity(value.len());
    for &c in value {
        if c == space {
            if reading_non_space {
                space_start = true;
                reading_non_space = false;
            }
            if space_start && !leading_space {
                space_start = false;
                buffer.push(c);
            }
        } else {
            reading_non_space = true;
            space_start = false;
            leading_space = false;
            buffer.push(c);
        }
    }
    if buffer.last() == Some(&space) {
        buffer.pop();
    }
    buffer
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::java_charset::JdkCharsets;
    use crate::tika::Undecidable;
    use crate::tika::sink::Step;
    use crate::tika::xml::sax::{self, ContentHandler, SaxError};
    use crate::tika::xml::state::AttributeDecl;

    struct Sink {
        attr_count: usize,
    }

    impl ContentHandler for Sink {
        fn start_element(&mut self, _: &str, _: &str, _: &str, attributes: &[Attribute]) -> Step {
            self.attr_count = attributes.len();
            Ok(())
        }
        fn end_element(&mut self, _: &str, _: &str, _: &str) -> Step {
            Ok(())
        }
        fn characters(&mut self, _: &[u16]) -> Step {
            Ok(())
        }
    }

    #[test]
    fn oversized_attlist_attribute_count_fails_with_element_attribute_limit() {
        let mut dtd = String::from("<!DOCTYPE r [<!ATTLIST r ");
        for i in 0..=ELEMENT_ATTRIBUTE_LIMIT {
            let _ = write!(dtd, "a{i} CDATA #IMPLIED ");
        }
        dtd.push_str(">]><r/>");

        let mut sink = Sink { attr_count: 0 };
        let err = sax::parse(dtd.as_bytes(), &mut sink, &JdkCharsets).unwrap_err();
        assert_eq!(err, SaxError::Parse("ElementAttributeLimit".to_owned()));
    }

    #[test]
    fn expanded_defaults_over_limit_fail_with_element_attribute_limit() {
        let mut doc = String::from("<!DOCTYPE r [<!ATTLIST r ");
        for i in 0..6_000 {
            let _ = write!(doc, "d{i} CDATA \"v\" ");
        }
        doc.push_str(">]><r ");
        for i in 0..4_001 {
            let _ = write!(doc, "s{i}=\"1\" ");
        }
        doc.push_str("/>");

        let mut sink = Sink { attr_count: 0 };
        let err = sax::parse(doc.as_bytes(), &mut sink, &JdkCharsets).unwrap_err();
        assert_eq!(err, SaxError::Parse("ElementAttributeLimit".to_owned()));
    }

    #[test]
    fn large_cumulative_dtd_default_values_halt_with_heap_undecidable() {
        let mut doc = String::from("<!DOCTYPE r [<!ATTLIST r ");
        let big = "x".repeat(512 * 1024);
        for i in 0..10 {
            let _ = write!(doc, "a{i} CDATA \"{big}\" ");
        }
        doc.push_str(">]><r/>");

        let mut sink = Sink { attr_count: 0 };
        let err = sax::parse(doc.as_bytes(), &mut sink, &JdkCharsets).unwrap_err();
        assert!(
            matches!(err, SaxError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn add_defaults_handles_ten_thousand_attributes_in_linear_time() {
        let mut decl = ElementDecl::new();
        for i in 0..ELEMENT_ATTRIBUTE_LIMIT {
            let name = format!("a{i}");
            let index = decl.attributes.len();
            decl.attribute_index.insert(name.clone(), index);
            decl.attributes.push(AttributeDecl {
                name,
                type_name: if i % 2 == 0 { "CDATA" } else { "NMTOKENS" },
                required: false,
                default: Some(vec![u16::from(b'd')]),
            });
        }
        let mut attributes: Vec<Attr> = (0..5_000)
            .map(|i| Attr {
                name: QName {
                    prefix: None,
                    local: format!("a{i}"),
                    raw: format!("a{i}"),
                    uri: None,
                },
                type_name: "CDATA",
                value: vec![u16::from(b' '), u16::from(b'x'), u16::from(b' ')],
                specified: true,
            })
            .collect();

        add_defaults(&mut attributes, &decl).expect("10k total attributes fit limit");
        assert_eq!(attributes.len(), ELEMENT_ATTRIBUTE_LIMIT);
        assert_eq!(
            attributes[0].value,
            vec![u16::from(b' '), u16::from(b'x'), u16::from(b' ')]
        );
        assert_eq!(attributes[1].value, vec![u16::from(b'x')]);
        assert!(!attributes[5_000].specified);
        assert_eq!(attributes[5_000].value, vec![u16::from(b'd')]);
    }
}
