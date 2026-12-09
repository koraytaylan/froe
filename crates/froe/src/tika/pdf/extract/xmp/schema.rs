//! jempbox 1.8.17's `XMPMetadata.getSchemaByClass` and the `XMPSchema`
//! getters Tika calls, over [`Dom`].

use super::dom::{DOCUMENT, Dom};
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The schema classes Tika asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    /// `XMPSchemaPDF`.
    Pdf,
    /// `XMPSchemaBasic`.
    Basic,
    /// `XMPSchemaDublinCore`.
    DublinCore,
    /// `XMPSchemaMediaManagement`.
    MediaManagement,
    /// `XMPSchemaPDFAId`, mapped only once Tika adds it.
    PdfaIdentification,
    /// Any other class `nsMappings` holds.
    Other,
}

/// `nsMappings.get(namespace)`: the class mapped to a namespace, with the
/// `PDF/A` identification schema once mapped.
fn class_of(namespace: &str, with_pdfa: bool) -> Option<Class> {
    Some(match namespace {
        "http://ns.adobe.com/pdf/1.3/" => Class::Pdf,
        "http://ns.adobe.com/xap/1.0/" => Class::Basic,
        "http://purl.org/dc/elements/1.1/" => Class::DublinCore,
        "http://ns.adobe.com/xap/1.0/mm/" => Class::MediaManagement,
        "http://www.aiim.org/pdfa/ns/id/" if with_pdfa => Class::PdfaIdentification,
        "http://ns.adobe.com/xap/1.0/rights/"
        | "http://ns.adobe.com/xap/1.0/bj/"
        | "http://ns.adobe.com/xmp/1.0/DynamicMedia/"
        | "http://ns.adobe.com/xap/1.0/t/pg/"
        | "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"
        | "http://ns.adobe.com/photoshop/1.0/" => Class::Other,
        _ => return None,
    })
}

/// An `XMPSchema`: its `rdf:Description` element and prefix.
pub(super) struct Schema<'d> {
    /// The document.
    dom: &'d Dom,
    /// The description element.
    element: usize,
    /// The prefix its namespace was declared with.
    pub(super) prefix: String,
}

/// `getSchemaByClass(class)`: the first schema of `getSchemas()` — every
/// `rdf:Description`, in document order, one schema per `xmlns:` attribute
/// naming a mapped namespace — whose class is `class`.
pub(super) fn schema_by_class(dom: &Dom, class: Class) -> Option<Schema<'_>> {
    let with_pdfa = class == Class::PdfaIdentification;
    for element in dom.elements_by_tag_name(DOCUMENT, "rdf:Description") {
        for (name, value) in dom.attributes(element) {
            if let Some(prefix) = name.strip_prefix("xmlns:")
                && class_of(value, with_pdfa) == Some(class)
            {
                return Some(Schema {
                    dom,
                    element,
                    prefix: prefix.to_owned(),
                });
            }
        }
    }
    None
}

impl Schema<'_> {
    /// The property name `prefix:local`.
    pub(super) fn name(&self, local: &str) -> String {
        format!("{}:{local}", self.prefix)
    }

    /// `getTextProperty(name)`: the description's attribute, else the
    /// first descendant element's string value.
    pub(super) fn text_property(&self, name: &str) -> Option<String> {
        if let Some(value) = self.dom.attribute(self.element, name) {
            return Some(value.to_owned());
        }
        self.dom
            .first_by_tag_name(self.element, name)
            .map(|node| self.dom.string_value(node))
    }

    /// `getIntegerProperty(name)`: `new Integer(text)` of a non-empty
    /// text property; a `NumberFormatException` escapes.
    pub(super) fn integer_property(&self, name: &str) -> PdfResult<Option<i32>> {
        let Some(text) = self.text_property(name).filter(|text| !text.is_empty()) else {
            return Ok(None);
        };
        if !text.is_ascii() {
            return Err(PdfError::Unsupported(
                "Integer.parseInt of a non-ASCII XMP integer".to_owned(),
            ));
        }
        let digits = text.strip_prefix(['+', '-']).unwrap_or(&text);
        let parsed = if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            None
        } else {
            text.strip_prefix('+').unwrap_or(&text).parse::<i32>().ok()
        };
        parsed.map(Some).ok_or_else(|| {
            PdfError::Runtime(format!(
                "NumberFormatException: For input string: \"{text}\""
            ))
        })
    }

    /// The `rdf:li` children of the first `container` element under the
    /// first `name` element: `getBagList` or `getSequenceList`.
    fn list(&self, name: &str, container: &str) -> Option<Vec<usize>> {
        let property = self.dom.first_by_tag_name(self.element, name)?;
        let list = self.dom.first_by_tag_name(property, container)?;
        Some(self.dom.child_elements(list, "rdf:li"))
    }

    /// `getBagList(name)`.
    pub(super) fn bag_list(&self, name: &str) -> Option<Vec<String>> {
        self.list(name, "rdf:Bag").map(|items| self.values(&items))
    }

    /// `getSequenceList(name)`.
    pub(super) fn sequence_list(&self, name: &str) -> Option<Vec<String>> {
        self.list(name, "rdf:Seq").map(|items| self.values(&items))
    }

    /// `getEventSequenceList(name)`: the elements of the sequence.
    pub(super) fn event_sequence(&self, name: &str) -> Option<Vec<usize>> {
        self.list(name, "rdf:Seq")
    }

    /// The string values of `items`.
    fn values(&self, items: &[usize]) -> Vec<String> {
        items
            .iter()
            .map(|&item| self.dom.string_value(item))
            .collect()
    }

    /// Every `rdf:li` under the first `rdf:Alt` under the first `name`.
    fn alternatives(&self, name: &str) -> Vec<usize> {
        self.dom
            .first_by_tag_name(self.element, name)
            .and_then(|property| self.dom.first_by_tag_name(property, "rdf:Alt"))
            .map(|alternative| self.dom.elements_by_tag_name(alternative, "rdf:li"))
            .unwrap_or_default()
    }

    /// `getLanguagePropertyLanguages(name)`: each item's `xml:lang`, ""
    /// where it has none.
    pub(super) fn languages(&self, name: &str) -> Vec<String> {
        self.alternatives(name)
            .into_iter()
            .map(|item| {
                self.dom
                    .attribute(item, "xml:lang")
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    /// `getLanguageProperty(name, language)` for a language listed by
    /// [`Self::languages`]: the first item in that language.
    pub(super) fn language_property(&self, name: &str, language: &str) -> Option<String> {
        self.alternatives(name)
            .into_iter()
            .find(|&item| self.dom.attribute(item, "xml:lang").unwrap_or_default() == language)
            .map(|item| self.dom.string_value(item))
    }

    /// The first `name` element under the description.
    pub(super) fn element(&self, name: &str) -> Option<usize> {
        self.dom.first_by_tag_name(self.element, name)
    }

    /// `XMLUtil.getStringValue(parent, name)`: `None` where jempbox throws
    /// a `NullPointerException` for a missing element.
    pub(super) fn child_value(&self, parent: usize, name: &str) -> Option<String> {
        self.dom
            .first_by_tag_name(parent, name)
            .map(|node| self.dom.string_value(node))
    }
}
