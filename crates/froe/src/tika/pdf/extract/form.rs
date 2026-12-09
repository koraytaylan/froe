//! The interactive form: `PDDocumentCatalog.getAcroForm` with Tika's
//! `TikaAcroFormFixup`, `PDAcroForm.getFields` and `PDFieldFactory`, and
//! `AbstractPDF2XHTML.extractAcroForm` with its `processAcroField` and
//! `addFieldString`.

use std::collections::HashSet;
use std::rc::Rc;

use super::lookup::{self, Node};
use super::strings::cos_to_string;
use super::{Extraction, Pdf, actions, values};
use crate::tika::pdf::cos::{Object, PdfError, PdfResult};

/// `AbstractPDF2XHTML.MAX_RECURSION_DEPTH`.
const MAXIMUM_RECURSION_DEPTH: usize = 100;

/// What `PDFieldFactory.createField` makes of a field dictionary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// `PDNonTerminalField`.
    NonTerminal,
    /// `PDTextField`.
    Text,
    /// `PDCheckBox` or `PDRadioButton` (`PDButton.getValue`).
    Button,
    /// `PDPushButton`, whose value is "".
    PushButton,
    /// `PDComboBox` or `PDListBox` (`PDChoice.getValueAsString`).
    Choice,
    /// `PDSignatureField`.
    Signature,
}

/// `PDButton.FLAG_RADIO`.
const FLAG_RADIO: i32 = 1 << 15;
/// `PDButton.FLAG_PUSHBUTTON`.
const FLAG_PUSHBUTTON: i32 = 1 << 16;

/// A `PDField`: its dictionary, its kind and the field it was created
/// under (not its `/Parent`).
pub(super) struct Field {
    /// The field dictionary.
    pub(super) node: Node,
    /// What the factory made of it.
    pub(super) kind: Kind,
    /// The non-terminal field it was created under.
    pub(super) parent: Option<Rc<Field>>,
}

/// `getAcroForm(fixup)`: the form dictionary, after checking that
/// `AcroFormDefaultsProcessor`'s changes to the default resources cannot
/// be seen anywhere else.
pub(super) fn acro_form(pdf: &Pdf<'_>) -> PdfResult<Option<Node>> {
    let Some(form) = lookup::dictionary(pdf.objects, pdf.catalog.dictionary(), "AcroForm")? else {
        return Ok(None);
    };
    check_fixup(pdf, &form)?;
    Ok(Some(form))
}

/// `verifyOrCreateDefaults`: it adds `/Font`, `/Helv` and `/ZaDb` to the
/// default resources where missing. froe's objects are not changed, so a
/// change another dictionary would see is refused.
fn check_fixup(pdf: &Pdf<'_>, form: &Node) -> PdfResult<()> {
    let objects = pdf.objects;
    let Some(resources_entry) = form.dictionary().get("DR").cloned() else {
        return Ok(());
    };
    let Some(resources) = lookup::item(objects, form.dictionary(), "DR")?
        .as_ref()
        .and_then(Node::of)
    else {
        return Ok(());
    };
    let shared = |entry: &Object| match entry {
        Object::Reference(key) => lookup::reference_count(objects, pdf.trailer, *key) > 1,
        _ => false,
    };
    let fonts_entry = resources.dictionary().get("Font").cloned();
    let fonts = lookup::dictionary(objects, resources.dictionary(), "Font")?;
    let changed_holder = match &fonts {
        None => Some(&resources_entry),
        Some(fonts) => {
            let complete =
                fonts.dictionary().contains("Helv") && fonts.dictionary().contains("ZaDb");
            if complete {
                None
            } else {
                match &fonts_entry {
                    Some(entry @ Object::Reference(_)) => Some(entry),
                    _ => Some(&resources_entry),
                }
            }
        }
    };
    if changed_holder.is_some_and(shared) {
        return Err(PdfError::Unsupported(
            "AcroFormDefaultsProcessor changes default resources other objects share".to_owned(),
        ));
    }
    Ok(())
}

/// `PDAcroForm.getFields`: the top-level fields `PDFieldFactory` creates.
fn fields(pdf: &Pdf<'_>, form: &Node) -> PdfResult<Vec<Rc<Field>>> {
    let Some(array) = lookup::array(pdf.objects, form.dictionary(), "Fields")? else {
        return Ok(Vec::new());
    };
    let mut fields = Vec::new();
    for element in array.iter() {
        if let Some(node) = lookup::element(pdf.objects, element)?
            .as_ref()
            .and_then(Node::of)
            && let Some(field) = create_field(pdf, node, None)?
        {
            fields.push(field);
        }
    }
    Ok(fields)
}

/// Whether `getFields()` is non-empty (`pdf:hasAcroFormFields`).
pub(super) fn has_fields(pdf: &Pdf<'_>, form: &Node) -> PdfResult<bool> {
    Ok(!fields(pdf, form)?.is_empty())
}

/// `PDFieldFactory.createField`.
fn create_field(
    pdf: &Pdf<'_>,
    node: Node,
    parent: Option<Rc<Field>>,
) -> PdfResult<Option<Rc<Field>>> {
    let objects = pdf.objects;
    if node.dictionary().contains("Kids")
        && let Some(kids) = lookup::array(objects, node.dictionary(), "Kids")?
    {
        for kid in kids.iter() {
            if let Some(kid) = lookup::element(objects, kid)?.as_ref().and_then(Node::of)
                && lookup::string(objects, kid.dictionary(), "T")?.is_some()
            {
                return Ok(Some(Rc::new(Field {
                    node,
                    kind: Kind::NonTerminal,
                    parent,
                })));
            }
        }
    }
    let kind = match field_type(pdf, &node)?.as_deref() {
        Some("Tx") => Kind::Text,
        Some("Ch") => Kind::Choice,
        Some("Sig") => Kind::Signature,
        Some("Btn") => {
            let flags = lookup::integer(objects, node.dictionary(), "Ff", 0)?;
            if flags & FLAG_RADIO == 0 && flags & FLAG_PUSHBUTTON != 0 {
                Kind::PushButton
            } else {
                Kind::Button
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(Rc::new(Field { node, kind, parent })))
}

/// `findFieldType`: `/FT`, else the `/Parent` (or `/P`) chain's, stopping
/// at a dictionary already seen.
fn field_type(pdf: &Pdf<'_>, node: &Node) -> PdfResult<Option<String>> {
    let mut seen = HashSet::new();
    let mut current = node.clone();
    loop {
        if !seen.insert(current.identity()) {
            return Ok(None);
        }
        if let Some(found) = lookup::name_or_string(pdf.objects, current.dictionary(), "FT")? {
            return Ok(Some(found));
        }
        let parent = match lookup::item(pdf.objects, current.dictionary(), "Parent")? {
            Some(parent) => Some(parent),
            None => lookup::item(pdf.objects, current.dictionary(), "P")?,
        };
        match parent.as_ref().and_then(Node::of) {
            Some(parent) => current = parent,
            None => return Ok(None),
        }
    }
}

impl Extraction<'_, '_, '_> {
    /// `extractAcroForm`.
    pub(super) fn extract_acro_form(&mut self) -> PdfResult<()> {
        let Some(form) = self.acro_form.clone() else {
            return Ok(());
        };
        if lookup::item(self.pdf.objects, form.dictionary(), "XFA")?.is_some() {
            return Err(PdfError::Unsupported(
                "XFA form content (XFAExtractor)".to_owned(),
            ));
        }
        let fields = fields(self.pdf, &form)?;
        self.start_with_class("div", "acroform")?;
        self.start("ol")?;
        for field in fields {
            self.process_field(&field, 0)?;
        }
        self.end("ol")?;
        self.end("div")
    }

    /// `processAcroField`.
    fn process_field(&mut self, field: &Rc<Field>, depth: usize) -> PdfResult<()> {
        if depth >= MAXIMUM_RECURSION_DEPTH {
            return Err(PdfError::Io("Hit max recursion depth.".to_owned()));
        }
        let objects = self.pdf.objects;
        // `getActions()` and its four getters only read, by `getCOSDictionary`.
        if let Some(actions) = lookup::dictionary(objects, field.node.dictionary(), "AA")? {
            for key in ["C", "F", "K", "V"] {
                lookup::dictionary(objects, actions.dictionary(), key)?;
            }
        }
        if field.kind != Kind::NonTerminal {
            for widget in widgets(self.pdf, &field.node)? {
                actions::widget_actions(self.pdf, &widget)?;
            }
        }
        self.add_field_string(field)?;
        if field.kind == Kind::NonTerminal {
            self.start("ol")?;
            for child in children(self.pdf, field)? {
                self.process_field(&child, depth + 1)?;
            }
            self.end("ol")?;
        }
        Ok(())
    }

    /// `addFieldString`: `partial name: value` as a list item.
    fn add_field_string(&mut self, field: &Field) -> PdfResult<()> {
        let objects = self.pdf.objects;
        let dictionary = field.node.dictionary();
        let partial_name = lookup::string(objects, dictionary, "T")?;
        let alternate_name = lookup::string(objects, dictionary, "TU")?;
        let mut text = String::new();
        if let Some(name) = &partial_name {
            text.push_str(name);
            text.push_str(": ");
        }
        let value = match field.kind {
            Kind::Text => values::text_value(self.pdf, field)?,
            Kind::NonTerminal => match lookup::item(objects, dictionary, "V")? {
                Some(value) => cos_to_string(&value)?,
                None => String::new(),
            },
            Kind::Button => values::button_value(self.pdf, field)?,
            Kind::PushButton => String::new(),
            Kind::Choice => values::choice_value(self.pdf, field)?,
            Kind::Signature => return self.write_signature(field),
        };
        if value != "null" {
            text.push_str(&value);
        }
        if alternate_name.is_some() || !text.is_empty() {
            self.start("li")?;
            self.characters(&text)?;
            self.end("li")?;
        }
        Ok(())
    }
}

/// `PDTerminalField.getWidgets`: the dictionary kids, or the field itself.
fn widgets(pdf: &Pdf<'_>, node: &Node) -> PdfResult<Vec<Node>> {
    let Some(kids) = lookup::array(pdf.objects, node.dictionary(), "Kids")? else {
        return Ok(vec![node.clone()]);
    };
    let mut widgets = Vec::new();
    for kid in kids.iter() {
        if let Some(widget) = lookup::element(pdf.objects, kid)?
            .as_ref()
            .and_then(Node::of)
        {
            widgets.push(widget);
        }
    }
    Ok(widgets)
}

/// `PDNonTerminalField.getChildren`.
fn children(pdf: &Pdf<'_>, field: &Rc<Field>) -> PdfResult<Vec<Rc<Field>>> {
    let Some(kids) = lookup::array(pdf.objects, field.node.dictionary(), "Kids")? else {
        return Ok(Vec::new());
    };
    let mut children = Vec::new();
    for kid in kids.iter() {
        let Some(kid) = lookup::element(pdf.objects, kid)?
            .as_ref()
            .and_then(Node::of)
        else {
            continue;
        };
        if kid.identity() == field.node.identity() {
            continue;
        }
        if let Some(child) = create_field(pdf, kid, Some(Rc::clone(field)))? {
            children.push(child);
        }
    }
    Ok(children)
}
