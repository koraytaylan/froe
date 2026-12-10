//! Form field values as `getValueAsString` gives them — `PDTextField`,
//! `PDButton`, `PDChoice` — and `AbstractPDF2XHTML.handleSignature`.

use std::collections::BTreeMap;

use super::form::Field;
use super::lookup::{self, Node};
use super::strings::text_string;
use super::{Extraction, Pdf, dates};
use crate::tika::metadata::Property;
use crate::tika::pdf::cos::{Object, PdfError, PdfResult, Stream};
use crate::tika::pdf::filter::decode_stream;

/// `TikaCoreProperties.HAS_SIGNATURE`.
const HAS_SIGNATURE: Property = Property::text("hasSignature");

/// `PDField.getInheritableAttribute(key)`: the field's own entry when it
/// has the key (even `null`), else the creating field's, else the form's.
fn inheritable(pdf: &Pdf<'_>, field: &Field, key: &str) -> PdfResult<Option<Object>> {
    let mut holder = field;
    loop {
        if holder.node.dictionary().contains(key) {
            return lookup::item(pdf.objects, holder.node.dictionary(), key);
        }
        match &holder.parent {
            Some(parent) => holder = parent,
            None => {
                return match lookup::dictionary(pdf.objects, pdf.catalog.dictionary(), "AcroForm")?
                {
                    Some(form) => lookup::item(pdf.objects, form.dictionary(), key),
                    None => Ok(None),
                };
            }
        }
    }
}

/// `PDTextField.getValueAsString`: the inheritable `/V` string, or a
/// stream's text, else "".
pub(super) fn text_value(pdf: &Pdf<'_>, field: &Field) -> PdfResult<String> {
    match inheritable(pdf, field, "V")? {
        Some(Object::String(bytes)) => Ok(text_string(&bytes)),
        Some(Object::Stream(stream)) => stream_text(pdf, &stream),
        _ => Ok(String::new()),
    }
}

/// `COSStream.toTextString`: the decoded data as a `COSString`'s text, or
/// "" when `createInputStream` throws an `IOException`.
pub(super) fn stream_text(pdf: &Pdf<'_>, stream: &Stream) -> PdfResult<String> {
    match decode_stream(stream, pdf.objects) {
        Ok(bytes) => Ok(text_string(&bytes)),
        Err(PdfError::Io(_)) => Ok(String::new()),
        Err(other) => Err(other),
    }
}

/// `PDButton.getValue`: the `/V` name, through the export values when it
/// is an index into them; "Off" without a name.
pub(super) fn button_value(pdf: &Pdf<'_>, field: &Field) -> PdfResult<String> {
    let Some(Object::Name(name)) = inheritable(pdf, field, "V")? else {
        return Ok("Off".to_owned());
    };
    let exports = match inheritable(pdf, field, "Opt")? {
        Some(Object::String(bytes)) => vec![text_string(&bytes)],
        Some(Object::Array(array)) => string_array(pdf, &array)?,
        _ => Vec::new(),
    };
    if !exports.is_empty()
        && let Some(index) = java_parse_int(&name)
        && let Ok(index) = usize::try_from(index)
        && index < exports.len()
    {
        return Ok(exports[index].clone());
    }
    Ok(name.to_string())
}

/// `COSArrayList.convertCOSStringCOSArrayToList`: every element cast to
/// `COSString`.
fn string_array(pdf: &Pdf<'_>, array: &[Object]) -> PdfResult<Vec<String>> {
    array
        .iter()
        .map(|element| match lookup::element(pdf.objects, element)? {
            Some(Object::String(bytes)) => Ok(text_string(&bytes)),
            None => Err(PdfError::Runtime(
                "NullPointerException: a null option".to_owned(),
            )),
            Some(_) => Err(PdfError::Runtime(
                "ClassCastException: an option is not a string".to_owned(),
            )),
        })
        .collect()
}

/// `Integer.parseInt(text, 10)`: an optional sign and digits
/// `Character.digit` reads (every BMP decimal digit) within `int`.
pub(super) fn java_parse_int(text: &str) -> Option<i32> {
    let units: Vec<u16> = text.encode_utf16().collect();
    crate::java::parse_java_i32(&units)
}

/// `PDChoice.getValueAsString`: `Arrays.toString` of the field's own `/V`
/// (a string or an array of strings).
pub(super) fn choice_value(pdf: &Pdf<'_>, field: &Field) -> PdfResult<String> {
    let values = match lookup::item(pdf.objects, field.node.dictionary(), "V")? {
        Some(Object::String(bytes)) => vec![text_string(&bytes)],
        Some(Object::Array(array)) => string_array(pdf, &array)?,
        _ => Vec::new(),
    };
    Ok(format!("[{}]", values.join(", ")))
}

impl Extraction<'_, '_, '_> {
    /// `handleSignature`: the signature dictionary's name, contact, place,
    /// reason and date as a nested list. Tika counts the keys, not the
    /// values, so any signature dictionary writes the list.
    pub(super) fn write_signature(&mut self, field: &Field) -> PdfResult<()> {
        let objects = self.pdf.objects;
        let Some(signature) = lookup::item(objects, field.node.dictionary(), "V")?
            .as_ref()
            .and_then(Node::of)
        else {
            return Ok(());
        };
        let dictionary = signature.dictionary();
        let mut values: BTreeMap<&str, Option<String>> = BTreeMap::new();
        values.insert("name", lookup::string(objects, dictionary, "Name")?);
        values.insert(
            "contactInfo",
            lookup::string(objects, dictionary, "ContactInfo")?,
        );
        values.insert("location", lookup::string(objects, dictionary, "Location")?);
        values.insert("reason", lookup::string(objects, dictionary, "Reason")?);
        if let Some(Object::String(bytes)) = lookup::item(objects, dictionary, "M")?
            && let Some(date) = dates::signature_date(&text_string(&bytes))
        {
            values.insert("date", Some(date));
        }
        self.document.metadata.set(&HAS_SIGNATURE, "true");
        self.start("li")?;
        self.start("ol")?;
        for value in values.into_values().flatten() {
            if !value.is_empty() {
                self.start("li")?;
                self.characters(&value)?;
                self.end("li")?;
            }
        }
        self.end("ol")?;
        self.end("li")
    }
}
