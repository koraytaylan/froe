//! `PDFParser.parse`'s metadata before the text: `pdf:encrypted`, the
//! content type, `extractMetadata` (access permissions, language, form
//! fields, XMP, the document information dictionary, versions and
//! extensions), then `pdf:hasXFA` and `pdf:hasMarkedContent`. Every value
//! present when the body starts is a newline of the text, so the sets and
//! adds follow Tika's order and conditions exactly.

use super::lookup::{self, Node};
use super::properties as names;
use super::strings::{java_float, text_string};
use super::{Pdf, dates, form};
use crate::tika::JavaCharsets;
use crate::tika::metadata::{Metadata, Property, TITLE};
use crate::tika::pdf::cos::{Object, PdfError, PdfResult};

/// The bits `AccessPermission` tests, in `extractMetadata`'s order:
/// accessibility, extraction, assembly, form filling, modification,
/// annotation, printing, faithful printing.
const PERMISSION_BITS: [u32; 8] = [10, 5, 11, 9, 4, 6, 3, 12];

/// The document information keys Tika handles itself.
const HANDLED_KEYS: [&str; 9] = [
    "Author",
    "Creator",
    "CreationDate",
    "ModDate",
    "Keywords",
    "Producer",
    "Subject",
    "Title",
    "Trapped",
];

/// Writes the metadata `PDFParser.parse` sets before `PDF2XHTML` runs.
pub(super) fn extract(
    pdf: &Pdf<'_>,
    acro_form: Option<&Node>,
    metadata: &mut Metadata,
    charsets: &dyn JavaCharsets,
) -> PdfResult<()> {
    metadata.set(
        &names::IS_ENCRYPTED,
        if pdf.encrypted { "true" } else { "false" },
    );
    metadata.set_name("Content-Type", "application/pdf");
    for (property, bit) in names::ACCESS_PERMISSIONS.iter().zip(PERMISSION_BITS) {
        let allowed = pdf.permissions & (1 << (bit - 1)) != 0;
        metadata.set(property, if allowed { "true" } else { "false" });
    }
    if let Some(language) = lookup::string(pdf.objects, pdf.catalog.dictionary(), "Lang")? {
        metadata.set(&names::LANGUAGE, &language);
    }
    if let Some(form) = acro_form {
        let mut visits = 0;
        if form::has_fields(pdf, form, &mut visits)? {
            metadata.set(&names::HAS_ACROFORM_FIELDS, "true");
        }
    }
    super::xmp::extract(pdf, metadata, charsets)?;
    document_information(pdf, metadata)?;
    let version = java_float(pdf.version);
    metadata.set(&names::PDF_VERSION, &version);
    metadata.add_name("dc:format", &format!("application/pdf; version={version}"));
    extensions(pdf, metadata)?;
    // `AccessChecker` does not check by default; then `parse` itself:
    let has_xfa = acro_form.is_some_and(|form| form.dictionary().contains("XFA"));
    metadata.set(&names::HAS_XFA, if has_xfa { "true" } else { "false" });
    let marked = has_marked_content(pdf)?;
    metadata.set(
        &names::HAS_MARKED_CONTENT,
        if marked { "true" } else { "false" },
    );
    Ok(())
}

/// The document information dictionary's part of `extractMetadata`.
fn document_information(pdf: &Pdf<'_>, metadata: &mut Metadata) -> PdfResult<()> {
    let information =
        lookup::dictionary(pdf.objects, pdf.trailer, "Info")?.unwrap_or_else(Node::empty);
    let get = |key: &str| lookup::string(pdf.objects, information.dictionary(), key);
    let (title, author, creator) = (get("Title")?, get("Author")?, get("Creator")?);
    let (keywords, producer, subject) = (get("Keywords")?, get("Producer")?, get("Subject")?);
    let trapped = lookup::name_or_string(pdf.objects, information.dictionary(), "Trapped")?;
    metadata.set(&names::PAGE_COUNT, &page_count(pdf)?.to_string());
    add_property(metadata, &names::DOC_INFO_TITLE, title.as_deref())?;
    add_property(metadata, &names::DOC_INFO_CREATOR, author.as_deref())?;
    if metadata.get(names::CREATOR.name).is_none() {
        add_property(metadata, &names::CREATOR, author.as_deref())?;
    }
    if metadata.get(TITLE.name).is_none() {
        add_property(metadata, &TITLE, title.as_deref())?;
    }
    add_property(metadata, &names::DOC_INFO_TITLE, title.as_deref())?;
    add_property(metadata, &names::DOC_INFO_CREATOR, author.as_deref())?;
    add_property(metadata, &names::CREATOR_TOOL, creator.as_deref())?;
    add_property(metadata, &names::DOC_INFO_CREATOR_TOOL, creator.as_deref())?;
    add_property(metadata, &names::KEYWORDS, keywords.as_deref())?;
    add_property(metadata, &names::DOC_INFO_KEY_WORDS, keywords.as_deref())?;
    add_name(metadata, "producer", producer.as_deref())?;
    add_property(metadata, &names::DOC_INFO_PRODUCER, producer.as_deref())?;
    add_property(metadata, &names::DOC_INFO_SUBJECT, subject.as_deref())?;
    add_property(metadata, &names::TRANSITION_SUBJECT, subject.as_deref())?;
    add_name(metadata, "trapped", trapped.as_deref())?;
    add_property(metadata, &names::DOC_INFO_TRAPPED, trapped.as_deref())?;
    let created = date(pdf, &information, "CreationDate")?;
    for property in [
        &names::DEPRECATED_CREATED,
        &names::DOC_INFO_CREATED,
        &names::CREATED,
    ] {
        set_date(metadata, property, created.as_deref());
    }
    let modified = date(pdf, &information, "ModDate")?;
    for property in [
        &names::LAST_MODIFIED,
        &names::MODIFIED,
        &names::DOC_INFO_MODIFICATION_DATE,
    ] {
        set_date(metadata, property, modified.as_deref());
    }
    for (key, _) in information.dictionary().entries() {
        if HANDLED_KEYS.contains(&key) {
            continue;
        }
        let value = lookup::item(pdf.objects, information.dictionary(), key)?;
        add_custom(pdf, metadata, key, value.as_ref())?;
        add_custom(
            pdf,
            metadata,
            &format!("{}{key}", names::CUSTOM_PREFIX),
            value.as_ref(),
        )?;
    }
    Ok(())
}

/// `PDDocument.getNumberOfPages`: the page tree root's `/Count`.
fn page_count(pdf: &Pdf<'_>) -> PdfResult<i32> {
    let Some(root) = lookup::dictionary(pdf.objects, pdf.catalog.dictionary(), "Pages")? else {
        return Err(PdfError::Runtime(
            "IllegalArgumentException: page tree root cannot be null".to_owned(),
        ));
    };
    if let Some(Object::Name(kind)) = lookup::item(pdf.objects, root.dictionary(), "Type")?
        && &*kind == "Page"
    {
        return Ok(1);
    }
    lookup::integer(pdf.objects, root.dictionary(), "Count", 0)
}

/// `COSDictionary.getDate(key)`, formatted.
fn date(pdf: &Pdf<'_>, information: &Node, key: &str) -> PdfResult<Option<String>> {
    match lookup::item(pdf.objects, information.dictionary(), key)? {
        Some(Object::String(bytes)) => Ok(dates::parse_date(&text_string(&bytes))),
        _ => Ok(None),
    }
}

/// `addMetadata(Metadata, Property, Calendar)`: `set` when there is a date.
fn set_date(metadata: &mut Metadata, property: &Property, date: Option<&str>) {
    if let Some(date) = date {
        metadata.set(property, date);
    }
}

/// `PDFParser.decode`: a value of at least eight characters opening with
/// an octal-escaped byte order mark (`PDFEncodedStringDecoder
/// .shouldDecode`) is re-parsed as the body of a literal PDF string — its
/// ISO-8859-1 bytes (`?` for anything else) inside parentheses, read by
/// `parseCOSString` — and replaced by that string's text; where the parse
/// throws its `IOException` the value stays as it is.
pub(super) fn decode(value: &str) -> PdfResult<String> {
    let boms = ["\\376\\377", "\\377\\376", "\\357\\273\\277"];
    if value.encode_utf16().count() < 8 || !boms.iter().any(|bom| value.starts_with(bom)) {
        return Ok(value.to_owned());
    }
    let mut bytes = Vec::with_capacity(value.len() + 2);
    bytes.push(b'(');
    bytes.extend(
        value
            .chars()
            .map(|character| u8::try_from(u32::from(character)).unwrap_or(b'?')),
    );
    bytes.push(b')');
    match crate::tika::pdf::parser::parse_string(&bytes) {
        Ok(Object::String(parsed)) => Ok(text_string(&parsed)),
        Ok(_) | Err(PdfError::Io(_)) => Ok(value.to_owned()),
        Err(other) => Err(other),
    }
}

/// `addMetadata(Metadata, Property, String)`: adds unless the property is
/// single-valued and already set.
pub(super) fn add_property(
    metadata: &mut Metadata,
    property: &Property,
    value: Option<&str>,
) -> PdfResult<()> {
    let Some(value) = value else {
        return Ok(());
    };
    let decoded = decode(value)?;
    if property.multi_valued || metadata.get(property.name).is_none() {
        metadata
            .add(property, &decoded)
            .map_err(|error| PdfError::Runtime(format!("PropertyTypeException: {}", error.name)))?;
    }
    Ok(())
}

/// `addMetadata(Metadata, String, String)`.
fn add_name(metadata: &mut Metadata, name: &str, value: Option<&str>) -> PdfResult<()> {
    if let Some(value) = value {
        metadata.add_name(name, &decode(value)?);
    }
    Ok(())
}

/// `addMetadata(Metadata, String, COSBase)` for a custom key: each element
/// of an array, a string's text, any other object's `toString` but a
/// dictionary's.
fn add_custom(
    pdf: &Pdf<'_>,
    metadata: &mut Metadata,
    name: &str,
    value: Option<&Object>,
) -> PdfResult<()> {
    match value {
        None | Some(Object::Dictionary(_) | Object::Stream(_)) => Ok(()),
        Some(Object::Array(elements)) => {
            for element in elements.iter() {
                // `toList()` keeps references unresolved and `null` as `COSNull`.
                add_custom(pdf, metadata, name, Some(element))?;
            }
            Ok(())
        }
        Some(Object::String(bytes)) => add_name(metadata, name, Some(&text_string(bytes))),
        Some(other) => add_name(
            metadata,
            name,
            Some(&super::strings::cos_to_string(pdf.objects, other)?),
        ),
    }
}

/// The catalog's `/Extensions`: Adobe's extension level, or the name of
/// another extension.
fn extensions(pdf: &Pdf<'_>, metadata: &mut Metadata) -> PdfResult<()> {
    let Some(extensions) = lookup::item(pdf.objects, pdf.catalog.dictionary(), "Extensions")?
    else {
        return Ok(());
    };
    let extensions = Node::of(&extensions).ok_or_else(class_cast)?;
    for (name, _) in extensions.dictionary().entries() {
        if name != "ADBE" {
            metadata.set_name("pdf:foundNonAdobeExtensionName", name);
            continue;
        }
        let Some(adobe) = lookup::item(pdf.objects, extensions.dictionary(), name)? else {
            continue;
        };
        let adobe = Node::of(&adobe).ok_or_else(class_cast)?;
        let base_version = lookup::name_or_string(pdf.objects, adobe.dictionary(), "BaseVersion")?;
        let level = lookup::integer(pdf.objects, adobe.dictionary(), "ExtensionLevel", -1)?;
        if level != -1 {
            let base_version = base_version.as_deref().unwrap_or("null");
            let version = format!("{base_version} Adobe Extension Level {level}");
            metadata.set(&names::PDF_EXTENSION_VERSION, &version);
            metadata.add_name(
                "dc:format",
                &format!("application/pdf; version=\"{version}\""),
            );
        }
    }
    Ok(())
}

/// A `(COSDictionary)` cast of something else.
fn class_cast() -> PdfError {
    PdfError::Runtime("ClassCastException: /Extensions entry is not a dictionary".to_owned())
}

/// `PDFParser.hasMarkedContent`: a structure tree root whose `/K` is a
/// non-empty dictionary or array.
fn has_marked_content(pdf: &Pdf<'_>) -> PdfResult<bool> {
    let Some(root) = lookup::dictionary(pdf.objects, pdf.catalog.dictionary(), "StructTreeRoot")?
    else {
        return Ok(false);
    };
    Ok(match lookup::item(pdf.objects, root.dictionary(), "K")? {
        Some(Object::Array(array)) => !array.is_empty(),
        Some(other) => other
            .as_dictionary()
            .is_some_and(|dictionary| !dictionary.is_empty()),
        None => false,
    })
}
