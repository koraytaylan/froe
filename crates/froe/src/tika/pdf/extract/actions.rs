//! The action getters `AbstractPDF2XHTML` calls before
//! `handleDestinationOrAction` drops their result (`extractActions` is
//! false by default). They write nothing, but several `PDFBox` getters cast
//! the entry to `COSDictionary`, so a non-dictionary entry throws a
//! `ClassCastException` that ends the parse.

use super::Pdf;
use super::lookup::{self, Node};
use crate::tika::pdf::cos::{Dictionary, PdfError, PdfResult};

/// `(COSDictionary) actions.getDictionaryObject(key)`.
fn cast(pdf: &Pdf<'_>, dictionary: &Dictionary, key: &str) -> PdfResult<()> {
    match lookup::item(pdf.objects, dictionary, key)? {
        Some(value) if value.as_dictionary().is_none() => Err(PdfError::Runtime(format!(
            "ClassCastException: the /{key} action is not a dictionary"
        ))),
        _ => Ok(()),
    }
}

/// `getCOSDictionary(key)`, which only reads.
fn read(pdf: &Pdf<'_>, dictionary: &Dictionary, key: &str) -> PdfResult<()> {
    lookup::item(pdf.objects, dictionary, key).map(|_| ())
}

/// `handleWidget`: `getAction()` and the `PDAnnotationAdditionalActions`
/// getters in Tika's order.
pub(super) fn widget_actions(pdf: &Pdf<'_>, widget: &Node) -> PdfResult<()> {
    read(pdf, widget.dictionary(), "A")?;
    let Some(actions) = lookup::item(pdf.objects, widget.dictionary(), "AA")?
        .as_ref()
        .and_then(Node::of)
    else {
        return Ok(());
    };
    let actions = actions.dictionary();
    cast(pdf, actions, "Bl")?;
    read(pdf, actions, "D")?;
    for key in ["E", "Fo", "PC", "PI", "PO", "PV", "U", "X"] {
        cast(pdf, actions, key)?;
    }
    Ok(())
}

/// `page.getActions()` with `getC()` and `getO()`.
pub(super) fn page_actions(pdf: &Pdf<'_>, page: &Dictionary) -> PdfResult<()> {
    if let Some(actions) = lookup::item(pdf.objects, page, "AA")?
        .as_ref()
        .and_then(Node::of)
    {
        cast(pdf, actions.dictionary(), "C")?;
        read(pdf, actions.dictionary(), "O")?;
    }
    Ok(())
}

/// The catalog's `getActions()` with `getDP()`, `getDS()`, `getWC()`,
/// `getWP()` and `getWS()`.
pub(super) fn document_actions(pdf: &Pdf<'_>) -> PdfResult<()> {
    if let Some(actions) = lookup::dictionary(pdf.objects, pdf.catalog.dictionary(), "AA")? {
        for key in ["DP", "DS", "WC", "WP", "WS"] {
            cast(pdf, actions.dictionary(), key)?;
        }
    }
    Ok(())
}

/// `PDOutlineItem.getAction()`.
pub(super) fn outline_action(pdf: &Pdf<'_>, item: &Node) -> PdfResult<()> {
    cast(pdf, item.dictionary(), "A")
}
