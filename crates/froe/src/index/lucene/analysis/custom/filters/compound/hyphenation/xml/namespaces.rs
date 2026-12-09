//! Namespace binding as the image's Xerces does it, in its two places.
//!
//! Without a DOCTYPE, the namespace scanner binds itself
//! (`XMLNSDocumentScannerImpl`, `XML11NSDocumentScannerImpl`): it checks
//! each declaration as it reads it, and the element and the attributes
//! once the tag is read. With a DOCTYPE, the document has a DTD grammar,
//! the scanner leaves binding to the DTD validator (`XMLNSDTDValidator`,
//! `XML11NSDTDValidator`), and only checks for repeated raw names while
//! reading; the validator binds after adding the declared defaults.

use super::input::Scanner;
use super::{Attribute, XmlError};
use std::fmt::Write as _;

/// The namespace bound to `xml`.
const XML_URI: &str = "http://www.w3.org/XML/1998/namespace";
/// The namespace bound to `xmlns`.
const XMLNS_URI: &str = "http://www.w3.org/2000/xmlns/";
/// `CantBindXMLNS`.
const CANT_BIND_XMLNS: &str = "The prefix \"xmlns\" cannot be bound to any namespace explicitly; neither can the namespace for \"xmlns\" be bound to any prefix explicitly.";
/// `CantBindXML`.
const CANT_BIND_XML: &str = "The prefix \"xml\" cannot be bound to any namespace other than its usual namespace; neither can the namespace for \"xml\" be bound to any prefix other than \"xml\".";
/// `XMLAttributesImpl.SIZE_LIMIT`: above it duplicates are found by hashing.
const SIZE_LIMIT: usize = 20;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// A name with the colon that splits it, if any.
#[derive(Clone)]
pub(super) struct QualifiedName {
    /// The raw name.
    pub(super) raw: Vec<u16>,
    /// Where its prefix ends.
    pub(super) colon: Option<usize>,
}

impl QualifiedName {
    /// A declared attribute's name as the validator splits it: at its
    /// first colon, wherever it is.
    pub(super) fn split(raw: Vec<u16>) -> Self {
        let colon = raw.iter().position(|&unit| unit == u16::from(b':'));
        Self { raw, colon }
    }

    /// The prefix, when the name has a colon.
    pub(super) fn prefix(&self) -> Option<&[u16]> {
        self.colon.map(|at| &self.raw[..at])
    }

    /// The local part.
    pub(super) fn local(&self) -> &[u16] {
        self.colon.map_or(&self.raw[..], |at| &self.raw[at + 1..])
    }

    /// The prefix, an absent one empty, as namespace lookups take it.
    fn prefix_or_empty(&self) -> &[u16] {
        self.prefix().unwrap_or(&[])
    }

    /// Whether the attribute declares a namespace: `xmlns:p` or `xmlns`.
    fn declares_namespace(&self) -> bool {
        let xmlns = units("xmlns");
        match self.prefix() {
            Some(prefix) if prefix == xmlns => true,
            Some(prefix) if !prefix.is_empty() => false,
            _ => self.local() == xmlns,
        }
    }

    /// `QName.toString()`, without a namespace.
    fn describe(&self) -> String {
        let mut out = String::new();
        if let Some(prefix) = self.prefix() {
            let _ = write!(out, "prefix=\"{}\",", text(prefix));
        }
        format!(
            "{out}localpart=\"{}\",rawname=\"{}\"",
            text(self.local()),
            text(&self.raw)
        )
    }
}

/// An attribute of the tag being read.
pub(super) struct TagAttribute {
    /// Its name.
    pub(super) name: QualifiedName,
    /// Its normalized value.
    pub(super) value: Vec<u16>,
    /// The namespace it is bound to, once known.
    uri: Option<Vec<u16>>,
}

impl TagAttribute {
    /// An attribute read or defaulted, not yet bound.
    pub(super) fn new(name: QualifiedName, value: Vec<u16>) -> Self {
        Self {
            name,
            value,
            uri: None,
        }
    }
}

/// What a namespace declaration may not bind, in the order Xerces checks.
fn forbidden_binding(name: &QualifiedName, uri: &[u16]) -> Option<&'static str> {
    let xmlns = units("xmlns");
    if name.prefix() == Some(&xmlns[..]) && name.local() == xmlns || uri == units(XMLNS_URI) {
        return Some(CANT_BIND_XMLNS);
    }
    let binds_xml = name.local() == units("xml");
    if binds_xml != (uri == units(XML_URI)) {
        return Some(CANT_BIND_XML);
    }
    None
}

/// The prefix a declaration binds: its local part, the default
/// namespace's for `xmlns`.
fn declared_prefix(name: &QualifiedName) -> Vec<u16> {
    if name.local() == units("xmlns") {
        Vec::new()
    } else {
        name.local().to_vec()
    }
}

/// `checkDuplicatesNS`: the attribute repeating an earlier one's local
/// part and namespace — pairwise up to twenty attributes, the first such
/// in order above.
fn repeated(attributes: &[TagAttribute]) -> Option<&TagAttribute> {
    let same = |left: &TagAttribute, right: &TagAttribute| {
        left.name.local() == right.name.local() && left.uri == right.uri
    };
    if attributes.len() <= SIZE_LIMIT {
        return attributes.iter().enumerate().find_map(|(index, first)| {
            attributes[index + 1..]
                .iter()
                .find(|second| same(first, second))
        });
    }
    attributes
        .iter()
        .enumerate()
        .find(|(index, attribute)| {
            attributes[..*index]
                .iter()
                .any(|earlier| same(earlier, attribute))
        })
        .map(|(_, attribute)| attribute)
}

impl Scanner<'_> {
    /// The namespace `prefix` is bound to in the open contexts.
    pub(super) fn namespace_of(&self, prefix: &[u16]) -> Option<Vec<u16>> {
        if prefix == units("xml") {
            return Some(units(XML_URI));
        }
        if prefix == units("xmlns") {
            return Some(units(XMLNS_URI));
        }
        for context in self.namespaces.iter().rev() {
            if let Some((_, uri)) = context
                .iter()
                .rev()
                .find(|(declared, _)| declared == prefix)
            {
                return uri.clone();
            }
        }
        None
    }

    /// `NamespaceSupport.declarePrefix`: `false` for `xml` and `xmlns`.
    fn declare_prefix(&mut self, prefix: Vec<u16>, uri: &[u16]) -> bool {
        if prefix == units("xml") || prefix == units("xmlns") {
            return false;
        }
        let uri = (!uri.is_empty()).then(|| uri.to_vec());
        let Some(context) = self.namespaces.last_mut() else {
            return true;
        };
        match context.iter_mut().find(|(declared, _)| *declared == prefix) {
            Some(entry) => entry.1 = uri,
            None => context.push((prefix, uri)),
        }
        true
    }

    /// Whether the innermost context already declares `prefix`.
    fn declares_here(&self, prefix: &[u16]) -> bool {
        self.namespaces
            .last()
            .is_some_and(|context| context.iter().any(|(declared, _)| declared == prefix))
    }

    /// The scanner's checks on a namespace declaration it has just read,
    /// without a DOCTYPE. `xmlns_declared` remembers a declaration
    /// `declarePrefix` refused, as a second one is a repeat.
    pub(super) fn declare_while_scanning(
        &mut self,
        element: &[u16],
        attribute: &mut TagAttribute,
        xmlns_declared: &mut bool,
    ) -> Result<(), XmlError> {
        if !attribute.name.declares_namespace() {
            if self.xml11
                && let Some(prefix) = attribute.name.prefix()
            {
                attribute.uri = self.namespace_of(prefix);
            }
            return Ok(());
        }
        let uri = attribute.value.clone();
        if let Some(message) = forbidden_binding(&attribute.name, &uri) {
            return Err(self.fatal(message));
        }
        let prefix = declared_prefix(&attribute.name);
        if self.xml11 {
            self.declare_prefix(prefix, &uri);
            attribute.uri = Some(units(XMLNS_URI));
            return Ok(());
        }
        if uri.is_empty() && attribute.name.local() != units("xmlns") {
            return Err(self.fatal(format!(
                "The value of the attribute \"{}\" is invalid. Prefixed namespace bindings may not be empty.",
                attribute.name.describe()
            )));
        }
        let repeat = self.declares_here(&prefix) || {
            let declared = self.declare_prefix(prefix, &uri);
            !declared && std::mem::replace(xmlns_declared, true)
        };
        if repeat {
            return Err(self.fatal(format!(
                "Attribute \"{}\" was already specified for element \"{}\".",
                text(&attribute.name.raw),
                text(element)
            )));
        }
        Ok(())
    }

    /// The scanner's binding once the tag is read, without a DOCTYPE.
    pub(super) fn bind_after_scanning(
        &self,
        element: &QualifiedName,
        attributes: &mut [TagAttribute],
    ) -> Result<(), XmlError> {
        self.bind_element(element)?;
        for attribute in attributes.iter_mut() {
            let prefix = attribute.name.prefix_or_empty().to_vec();
            let uri = self.namespace_of(&prefix);
            if attribute.uri.is_some() && attribute.uri == uri {
                continue;
            }
            let prefix = if attribute.name.declares_namespace() {
                units("xmlns")
            } else {
                prefix
            };
            if !prefix.is_empty() {
                attribute.uri = self.namespace_of(&prefix);
                self.check_attribute_bound(element, attribute, &prefix)?;
            }
        }
        if attributes.len() > 1
            && let Some(attribute) = repeated(attributes)
        {
            return Err(self.fatal(match &attribute.uri {
                Some(uri) => format!(
                    "Attribute \"{}\" bound to namespace \"{}\" was already specified for element \"{}\".",
                    text(attribute.name.local()),
                    text(uri),
                    text(&element.raw)
                ),
                None => format!(
                    "Attribute \"{}\" was already specified for element \"{}\".",
                    text(&attribute.name.raw),
                    text(&element.raw)
                ),
            }));
        }
        Ok(())
    }

    /// The DTD validator's `startNamespaceScope`: declarations in order,
    /// then the element, the attributes and their repeats.
    pub(super) fn bind_in_validator(
        &mut self,
        element: &QualifiedName,
        attributes: &mut [TagAttribute],
    ) -> Result<(), XmlError> {
        if element.prefix() == Some(&units("xmlns")[..]) {
            return Err(self.fatal(xmlns_prefix(element)));
        }
        for attribute in attributes.iter() {
            if !attribute.name.declares_namespace() {
                continue;
            }
            let uri = attribute.value.clone();
            if let Some(message) = forbidden_binding(&attribute.name, &uri) {
                return Err(self.fatal(message));
            }
            if uri.is_empty() && attribute.name.local() != units("xmlns") && !self.xml11 {
                return Err(self.fatal(format!(
                    "The value of the attribute \"{}\" is invalid. Prefixed namespace bindings may not be empty.",
                    text(&attribute.name.raw)
                )));
            }
            self.declare_prefix(declared_prefix(&attribute.name), &uri);
        }
        self.bind_element(element)?;
        for attribute in attributes.iter_mut() {
            if attribute.name.raw == units("xmlns") {
                attribute.uri = Some(units(XMLNS_URI));
                continue;
            }
            let prefix = attribute.name.prefix_or_empty().to_vec();
            if !prefix.is_empty() {
                attribute.uri = self.namespace_of(&prefix);
                self.check_attribute_bound(element, attribute, &prefix)?;
            }
        }
        for (index, first) in attributes.iter().enumerate() {
            let Some(uri) = first.uri.as_ref().filter(|uri| **uri != units(XMLNS_URI)) else {
                continue;
            };
            let repeats = attributes[index + 1..].iter().any(|second| {
                second.name.local() == first.name.local() && second.uri.as_ref() == Some(uri)
            });
            if repeats {
                return Err(self.fatal(format!(
                    "Attribute \"{}\" bound to namespace \"{}\" was already specified for element \"{}\".",
                    text(first.name.local()),
                    text(uri),
                    text(&element.raw)
                )));
            }
        }
        Ok(())
    }

    /// The element's prefix bound, `xmlns` refused.
    fn bind_element(&self, element: &QualifiedName) -> Result<(), XmlError> {
        let Some(prefix) = element.prefix() else {
            return Ok(());
        };
        if prefix == units("xmlns") {
            return Err(self.fatal(xmlns_prefix(element)));
        }
        if self.namespace_of(prefix).is_none() {
            return Err(self.fatal(format!(
                "The prefix \"{}\" for element \"{}\" is not bound.",
                text(prefix),
                text(&element.raw)
            )));
        }
        Ok(())
    }

    fn check_attribute_bound(
        &self,
        element: &QualifiedName,
        attribute: &TagAttribute,
        prefix: &[u16],
    ) -> Result<(), XmlError> {
        if attribute.uri.is_some() {
            return Ok(());
        }
        Err(self.fatal(format!(
            "The prefix \"{}\" for attribute \"{}\" associated with an element type \"{}\" is not bound.",
            text(prefix),
            text(&attribute.name.raw),
            text(&element.raw)
        )))
    }
}

/// `ElementXMLNSPrefix`.
fn xmlns_prefix(element: &QualifiedName) -> String {
    format!(
        "Element \"{}\" cannot have \"xmlns\" as its prefix.",
        text(&element.raw)
    )
}

/// The attributes SAX reports: namespace declarations removed.
pub(super) fn reported(attributes: Vec<TagAttribute>) -> Vec<Attribute> {
    let xmlns = units("xmlns");
    attributes
        .into_iter()
        .filter(|attribute| {
            attribute.name.prefix() != Some(&xmlns[..]) && attribute.name.raw != xmlns
        })
        .map(|attribute| Attribute {
            name: attribute.name.raw,
            value: attribute.value,
        })
        .collect()
}
