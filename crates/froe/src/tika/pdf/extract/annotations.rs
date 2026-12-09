//! The annotation part of `AbstractPDF2XHTML.endPage`: link URIs and
//! markup annotations' title, subject and contents, after
//! `PDPage.getAnnotations` and `PDAnnotation.createAnnotation`.

use super::lookup::{self, Node};
use super::strings::{java_trim, text_string};
use super::utf8::java_utf8;
use super::{Extraction, actions};
use crate::tika::pdf::cos::{Dictionary, Object, PdfError, PdfResult};

/// What `PDAnnotation.createAnnotation` makes of an annotation dictionary,
/// as far as `endPage` tells the classes apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// `PDAnnotationFileAttachment`.
    FileAttachment,
    /// `PDAnnotationLink`, which declares `getAction`.
    Link,
    /// `PDAnnotationWidget`, which declares `getAction` too.
    Widget,
    /// Any other `PDAnnotationMarkup`.
    Markup,
    /// `PDAnnotationPopup` or `PDAnnotationUnknown`.
    Plain,
}

/// The class of an annotation with subtype `subtype`.
fn class(subtype: Option<&str>) -> Class {
    match subtype {
        Some("FileAttachment") => Class::FileAttachment,
        Some("Link") => Class::Link,
        Some("Widget") => Class::Widget,
        Some(
            "Line" | "Stamp" | "Square" | "Circle" | "Text" | "Highlight" | "Underline"
            | "Squiggly" | "StrikeOut" | "FreeText" | "Polygon" | "PolyLine" | "Caret" | "Ink"
            | "Sound",
        ) => Class::Markup,
        _ => Class::Plain,
    }
}

impl Extraction<'_, '_, '_> {
    /// The `try` block of `AbstractPDF2XHTML.endPage`: annotations, the
    /// page's actions and the end of the page `div`.
    pub(super) fn end_page_body(&mut self, page: &Dictionary) -> PdfResult<()> {
        for (node, class) in self.annotations(page)? {
            match class {
                Class::FileAttachment => {
                    if lookup::item(self.pdf.objects, node.dictionary(), "FS")?.is_some() {
                        return Err(PdfError::Unsupported(
                            "a file attachment annotation (embedded document)".to_owned(),
                        ));
                    }
                }
                Class::Widget => actions::widget_actions(self.pdf, &node)?,
                _ => {}
            }
            if matches!(class, Class::Link | Class::Widget) {
                self.write_link(&node)?;
            }
            if matches!(class, Class::FileAttachment | Class::Markup) {
                self.write_markup(&node)?;
            }
        }
        actions::page_actions(self.pdf, page)?;
        self.end("div")
    }

    /// `PDPage.getAnnotations()`: every non-null element, each of which
    /// must be a dictionary.
    fn annotations(&self, page: &Dictionary) -> PdfResult<Vec<(Node, Class)>> {
        let objects = self.pdf.objects;
        let Some(Object::Array(array)) = lookup::item(objects, page, "Annots")? else {
            return Ok(Vec::new());
        };
        let mut annotations = Vec::new();
        for element in array.iter() {
            let Some(item) = lookup::element(objects, element)? else {
                continue;
            };
            let Some(node) = Node::of(&item) else {
                return Err(PdfError::Io("Error: Unknown annotation type".to_owned()));
            };
            let subtype = lookup::name_or_string(objects, node.dictionary(), "Subtype")?;
            let class = class(subtype.as_deref());
            annotations.push((node, class));
        }
        Ok(annotations)
    }

    /// `getActionURI` and the link `div`.
    fn write_link(&mut self, node: &Node) -> PdfResult<()> {
        let objects = self.pdf.objects;
        let Some(action) = lookup::item(objects, node.dictionary(), "A")?
            .as_ref()
            .and_then(Node::of)
        else {
            return Ok(());
        };
        if lookup::name_or_string(objects, action.dictionary(), "S")?.as_deref() != Some("URI") {
            return Ok(());
        }
        let Some(link) = uri(lookup::item(objects, action.dictionary(), "URI")?.as_ref()) else {
            return Ok(());
        };
        if java_trim(&link).is_empty() {
            return Ok(());
        }
        self.start_with_class("div", "annotation")?;
        self.start("a")?;
        self.characters(&link)?;
        self.end("a")?;
        self.end("div")
    }

    /// A markup annotation's title, subject and contents.
    fn write_markup(&mut self, node: &Node) -> PdfResult<()> {
        let objects = self.pdf.objects;
        let title = lookup::string(objects, node.dictionary(), "T")?;
        let subject = lookup::string(objects, node.dictionary(), "Subj")?;
        let contents = lookup::string(objects, node.dictionary(), "Contents")?;
        if title.is_none() && subject.is_none() && contents.is_none() {
            return Ok(());
        }
        self.start_with_class("div", "annotation")?;
        let parts = [
            ("annotationTitle", title),
            ("annotationSubject", subject),
            ("annotationContents", contents),
        ];
        for (class, value) in parts {
            if let Some(value) = value {
                self.start_with_class("div", class)?;
                self.characters(&value)?;
                self.end("div")?;
            }
        }
        self.end("div")
    }
}

/// `PDActionURI.getURI`: a string's text after a byte order mark, else
/// its bytes as UTF-8.
fn uri(value: Option<&Object>) -> Option<String> {
    let Some(Object::String(bytes)) = value else {
        return None;
    };
    if bytes.starts_with(&[0xFE, 0xFF]) || bytes.starts_with(&[0xFF, 0xFE]) {
        return Some(text_string(bytes));
    }
    Some(java_utf8(bytes))
}
