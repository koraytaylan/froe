//! The interactive form: `PDDocumentCatalog.getAcroForm` with Tika's
//! `TikaAcroFormFixup`, `PDAcroForm.getFields` and `PDFieldFactory`, and
//! `AbstractPDF2XHTML.extractAcroForm` with its `processAcroField` and
//! `addFieldString`.

use std::collections::HashSet;
use std::rc::Rc;

use super::lookup::{self, Node};
use super::strings::cos_to_string;
use super::{Extraction, Pdf, actions, values};
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `AbstractPDF2XHTML.MAX_RECURSION_DEPTH`.
const MAXIMUM_RECURSION_DEPTH: usize = 100;
/// Maximum total `AcroForm` field visits to bound exponential DAG traversal.
const MAX_FORM_FIELD_VISITS: usize = 100_000;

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

/// `getAcroForm(null)`: the catalog's form dictionary, which
/// [`super::fixup`] has already changed.
pub(super) fn acro_form(pdf: &Pdf<'_>) -> PdfResult<Option<Node>> {
    lookup::dictionary(pdf.objects, pdf.catalog.dictionary(), "AcroForm")
}

/// Checks and charges one `AcroForm` visit against `MAX_FORM_FIELD_VISITS`.
fn charge_visit(visits: &mut usize) -> PdfResult<()> {
    if *visits >= MAX_FORM_FIELD_VISITS {
        return Err(PdfError::Undecidable(
            crate::tika::Undecidable::Hang,
            "AcroForm field visits exceed limit".to_owned(),
        ));
    }
    *visits += 1;
    Ok(())
}

/// `PDAcroForm.getFields`: the top-level fields `PDFieldFactory` creates.
fn fields(pdf: &Pdf<'_>, form: &Node, visits: &mut usize) -> PdfResult<Vec<Rc<Field>>> {
    let Some(array) = lookup::array(pdf.objects, form.dictionary(), "Fields")? else {
        return Ok(Vec::new());
    };
    let mut fields = Vec::new();
    for element in array.iter() {
        charge_visit(visits)?;
        if let Some(node) = lookup::element(pdf.objects, element)?
            .as_ref()
            .and_then(Node::of)
            && let Some(field) = create_field(pdf, node, None, visits)?
        {
            fields.push(field);
        }
    }
    Ok(fields)
}

/// Whether `getFields()` is non-empty (`pdf:hasAcroFormFields`).
pub(super) fn has_fields(pdf: &Pdf<'_>, form: &Node, visits: &mut usize) -> PdfResult<bool> {
    let Some(array) = lookup::array(pdf.objects, form.dictionary(), "Fields")? else {
        return Ok(false);
    };
    for element in array.iter() {
        charge_visit(visits)?;
        if let Some(node) = lookup::element(pdf.objects, element)?
            .as_ref()
            .and_then(Node::of)
            && create_field(pdf, node, None, visits)?.is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `PDFieldFactory.createField`.
fn create_field(
    pdf: &Pdf<'_>,
    node: Node,
    parent: Option<Rc<Field>>,
    visits: &mut usize,
) -> PdfResult<Option<Rc<Field>>> {
    let objects = pdf.objects;
    if node.dictionary().contains("Kids")
        && let Some(kids) = lookup::array(objects, node.dictionary(), "Kids")?
    {
        for kid in kids.iter() {
            charge_visit(visits)?;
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
        if let Some(xfa) = lookup::item(self.pdf.objects, form.dictionary(), "XFA")?
            && !self.extract_xfa(&xfa)?
        {
            return Ok(());
        }
        let mut visits = 0;
        let fields = fields(self.pdf, &form, &mut visits)?;
        self.start_with_class("div", "acroform")?;
        self.start("ol")?;
        for field in fields {
            self.process_field(&field, 0, &mut visits)?;
        }
        self.end("ol")?;
        self.end("div")
    }

    /// `processAcroField`.
    fn process_field(
        &mut self,
        field: &Rc<Field>,
        depth: usize,
        visits: &mut usize,
    ) -> PdfResult<()> {
        charge_visit(visits)?;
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
            for widget in widgets(self.pdf, &field.node, visits)? {
                actions::widget_actions(self.pdf, &widget)?;
            }
        }
        self.add_field_string(field)?;
        if field.kind == Kind::NonTerminal {
            self.start("ol")?;
            for child in children(self.pdf, field, visits)? {
                self.process_field(&child, depth + 1, visits)?;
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
                Some(value) => cos_to_string(objects, &value)?,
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
fn widgets(pdf: &Pdf<'_>, node: &Node, visits: &mut usize) -> PdfResult<Vec<Node>> {
    let Some(kids) = lookup::array(pdf.objects, node.dictionary(), "Kids")? else {
        return Ok(vec![node.clone()]);
    };
    let mut widgets = Vec::new();
    for kid in kids.iter() {
        charge_visit(visits)?;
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
fn children(pdf: &Pdf<'_>, field: &Rc<Field>, visits: &mut usize) -> PdfResult<Vec<Rc<Field>>> {
    let Some(kids) = lookup::array(pdf.objects, field.node.dictionary(), "Kids")? else {
        return Ok(Vec::new());
    };
    let mut children = Vec::new();
    for kid in kids.iter() {
        charge_visit(visits)?;
        let Some(kid) = lookup::element(pdf.objects, kid)?
            .as_ref()
            .and_then(Node::of)
        else {
            continue;
        };
        if kid.identity() == field.node.identity() {
            continue;
        }
        if let Some(child) = create_field(pdf, kid, Some(Rc::clone(field)), visits)? {
            children.push(child);
        }
    }
    Ok(children)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::rc::Rc;

    use super::{MAX_FORM_FIELD_VISITS, acro_form, has_fields};
    use crate::tika::metadata::Metadata;
    use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError};
    use crate::tika::pdf::extract::{Extraction, Pdf};
    use crate::tika::sink::Document;
    use crate::tika::{JavaCharsets, Options, Undecidable};

    struct NoCharsets;

    impl JavaCharsets for NoCharsets {
        fn decode(&self, _: &str, _: &[u8]) -> Option<Vec<u16>> {
            None
        }
    }

    fn key(number: u64) -> ObjectKey {
        ObjectKey {
            number,
            generation: 0,
        }
    }

    fn reference(number: u64) -> Object {
        Object::Reference(key(number))
    }

    fn dict(entries: &[(&str, Object)]) -> Object {
        let mut dictionary = Dictionary::new();
        for (name, value) in entries {
            dictionary.set(name, value.clone());
        }
        Object::Dictionary(Rc::new(dictionary))
    }

    fn build_objects(entries: Vec<(u64, Object)>) -> (Objects, Dictionary) {
        let mut table = HashMap::new();
        for (number, object) in entries {
            table.insert(key(number), Ok(object));
        }
        let mut trailer = Dictionary::new();
        trailer.set("Root", reference(1));
        (Objects { table }, trailer)
    }

    #[test]
    fn repeated_non_field_kids_refs_hit_visit_limit() {
        let kids = Object::Array(Rc::new(vec![reference(11); 10]));
        let fields_array = Object::Array(Rc::new(vec![reference(10); 50_000]));
        let (objects, trailer) = build_objects(vec![
            (1, dict(&[("AcroForm", reference(2))])),
            (2, dict(&[("Fields", fields_array)])),
            (10, dict(&[("Kids", kids)])),
            (11, dict(&[])),
        ]);
        let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
        let form = acro_form(&pdf).unwrap().unwrap();

        let mut visits = 0;
        let has_fields_err = has_fields(&pdf, &form, &mut visits).unwrap_err();
        assert!(matches!(
            has_fields_err,
            PdfError::Undecidable(Undecidable::Hang, _)
        ));
        assert_eq!(visits, MAX_FORM_FIELD_VISITS);

        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = Options {
            write_limit: None,
            charsets: &NoCharsets,
        };
        let mut extraction = Extraction::new(&pdf, &mut document, Some(form), options);
        let extract_err = extraction.extract_acro_form().unwrap_err();
        assert!(matches!(
            extract_err,
            PdfError::Undecidable(Undecidable::Hang, _)
        ));
    }

    #[test]
    fn shared_terminal_field_widget_kids_hit_visit_limit() {
        let widget_kids = Object::Array(Rc::new(vec![reference(20); 10_000]));
        let fields_array = Object::Array(Rc::new(vec![reference(10); 6]));
        let (objects, trailer) = build_objects(vec![
            (1, dict(&[("AcroForm", reference(2))])),
            (2, dict(&[("Fields", fields_array)])),
            (
                10,
                dict(&[
                    ("FT", Object::Name(Rc::from("Tx"))),
                    ("T", Object::String(Rc::from(b"field".as_slice()))),
                    ("Kids", widget_kids),
                ]),
            ),
            (20, dict(&[])),
        ]);
        let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
        let form = acro_form(&pdf).unwrap();
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = Options {
            write_limit: None,
            charsets: &NoCharsets,
        };
        let mut extraction = Extraction::new(&pdf, &mut document, form, options);
        let err = extraction.extract_acro_form().unwrap_err();
        assert!(matches!(err, PdfError::Undecidable(Undecidable::Hang, _)));
    }

    #[test]
    fn non_terminal_children_hit_visit_limit() {
        let mut kids = Vec::with_capacity(MAX_FORM_FIELD_VISITS + 1);
        kids.push(reference(11));
        kids.resize(MAX_FORM_FIELD_VISITS + 1, reference(12));
        let (objects, trailer) = build_objects(vec![
            (1, dict(&[("AcroForm", reference(2))])),
            (
                2,
                dict(&[("Fields", Object::Array(Rc::new(vec![reference(10)])))]),
            ),
            (
                10,
                dict(&[
                    ("T", Object::String(Rc::from(b"root".as_slice()))),
                    ("Kids", Object::Array(Rc::new(kids))),
                ]),
            ),
            (
                11,
                dict(&[("T", Object::String(Rc::from(b"child".as_slice())))]),
            ),
            (12, dict(&[])),
        ]);
        let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
        let form = acro_form(&pdf).unwrap();
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = Options {
            write_limit: None,
            charsets: &NoCharsets,
        };
        let mut extraction = Extraction::new(&pdf, &mut document, form, options);
        let err = extraction.extract_acro_form().unwrap_err();
        assert!(matches!(err, PdfError::Undecidable(Undecidable::Hang, _)));
    }

    #[test]
    fn has_fields_short_circuits_on_first_valid_field() {
        let mut fields_vec = Vec::with_capacity(MAX_FORM_FIELD_VISITS + 1);
        fields_vec.push(reference(10));
        fields_vec.resize(MAX_FORM_FIELD_VISITS + 1, reference(11));
        let (objects, trailer) = build_objects(vec![
            (1, dict(&[("AcroForm", reference(2))])),
            (2, dict(&[("Fields", Object::Array(Rc::new(fields_vec)))])),
            (
                10,
                dict(&[
                    ("FT", Object::Name(Rc::from("Tx"))),
                    ("T", Object::String(Rc::from(b"ok".as_slice()))),
                ]),
            ),
            (11, dict(&[])),
        ]);
        let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
        let form = acro_form(&pdf).unwrap().unwrap();
        let mut visits = 0;
        assert!(has_fields(&pdf, &form, &mut visits).unwrap());
        assert_eq!(visits, 1);
    }
}
