//! The end of the pipeline: `XMLDTDValidator` and `XMLNSDTDValidator`
//! (only when the document has a `DOCTYPE`; otherwise the scanner binds
//! namespaces itself) and `AbstractSAXParser`, which calls the
//! `ContentHandler`.

use super::chars;
use super::sax::Attribute;
use super::state::{Attr, Parser, QName, TYPE_CHILDREN, XMLNS_URI};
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
        let declaration = self
            .grammar
            .as_ref()
            .and_then(|grammar| grammar.get(&element.raw))
            .cloned();
        let kind = declaration.as_ref().map_or(-1, |decl| decl.kind);
        if let Some(declaration) = &declaration {
            add_defaults(attributes, declaration);
        }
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
        for (i, first) in attributes.iter().enumerate() {
            let Some(uri) = &first.name.uri else { continue };
            if uri == XMLNS_URI {
                continue;
            }
            for second in &attributes[i + 1..] {
                if first.name.local == second.name.local && second.name.uri.as_ref() == Some(uri) {
                    return fatal("AttributeNSNotUnique");
                }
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
fn add_defaults(attributes: &mut Vec<Attr>, declaration: &super::state::ElementDecl) {
    for decl in &declaration.attributes {
        let cdata = decl.type_name == "CDATA";
        let specified = (!cdata || decl.required || decl.default.is_some())
            && attributes.iter().any(|attr| attr.name.raw == decl.name);
        if specified || decl.required {
            continue;
        }
        let Some(default) = &decl.default else {
            continue;
        };
        if attributes.iter().any(|attr| attr.name.raw == decl.name) {
            continue;
        }
        let (prefix, local) = match decl.name.split_once(':') {
            Some((prefix, local)) => (Some(prefix.to_owned()), local.to_owned()),
            None => (None, decl.name.clone()),
        };
        attributes.push(Attr {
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
    for attribute in attributes.iter_mut() {
        let Some(decl) = declaration
            .attributes
            .iter()
            .find(|decl| decl.name == attribute.name.raw)
        else {
            continue;
        };
        attribute.type_name = decl.type_name;
        if attribute.specified && decl.type_name != "CDATA" {
            attribute.value = normalize_attr_value(&attribute.value);
        }
    }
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
