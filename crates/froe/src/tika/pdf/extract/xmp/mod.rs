//! Tika 1.28.5's `PDMetadataExtractor.extract` over jempbox 1.8.17: the
//! catalog's `/Metadata` stream parsed by `XMLReaderUtils.buildDOM`, then
//! the Dublin Core, basic, PDF, media management (`JempboxExtractor
//! .extractXMPMM`) and `PDF/A` identification schemas, each value set or
//! added in Tika's order.

mod date;
mod dom;
mod encoding;
mod markup;
mod schema;
mod simple_date;

use super::Pdf;
use super::information::{add_property, decode};
use super::lookup;
use super::properties as names;
use super::strings::java_trim;
use crate::tika::JavaCharsets;
use crate::tika::metadata::{Metadata, Property, TITLE};
use crate::tika::pdf::cos::{Object, PdfError, PdfResult};
use crate::tika::pdf::filter::decode_stream;
use crate::tika::xml::sax::SaxError;
use date::Failure;
use dom::Dom;
use schema::{Class, Schema, schema_by_class};

/// `TikaCoreProperties.DESCRIPTION`.
const DESCRIPTION: Property = Property::composite(
    Property::text("dc:description"),
    &[Property::text("description")],
);
/// `TikaCoreProperties.CONTRIBUTOR`.
const CONTRIBUTOR: Property = Property::composite(
    Property::bag("dc:contributor"),
    &[Property::text("contributor")],
);
/// `DublinCore.TITLE`, without the composite's `title`.
const DUBLIN_CORE_TITLE: Property = Property::text("dc:title");
/// `PDF.PRODUCER`.
const PRODUCER: Property = Property::text("pdf:producer");
/// `XMP.CREATE_DATE`.
const CREATE_DATE: Property = Property::text("xmp:CreateDate");
/// `XMP.MODIFY_DATE`.
const MODIFY_DATE: Property = Property::text("xmp:ModifyDate");
/// `XMP.METADATA_DATE`.
const METADATA_DATE: Property = Property::text("xmp:MetadataDate");
/// `XMP.IDENTIFIER`.
const IDENTIFIER: Property = Property::bag("xmp:Identifier");
/// `XMP.ADVISORY`.
const ADVISORY: Property = Property::bag("xmp:Advisory");
/// `XMPMM.DOCUMENTID`.
const DOCUMENT_IDENTIFIER: Property = Property::text("xmpMM:DocumentID");
/// `XMPMM.DERIVED_FROM_DOCUMENTID`.
const DERIVED_DOCUMENT: Property = Property::text("xmpMM:DerivedFrom:DocumentID");
/// `XMPMM.DERIVED_FROM_INSTANCEID`.
const DERIVED_INSTANCE: Property = Property::text("xmpMM:DerivedFrom:InstanceID");
/// `XMPMM.HISTORY_EVENT_INSTANCEID`, `HISTORY_ACTION`, `HISTORY_WHEN` and
/// `HISTORY_SOFTWARE_AGENT`.
const HISTORY: [Property; 4] = [
    Property::bag("xmpMM:History:InstanceID"),
    Property::bag("xmpMM:History:Action"),
    Property::bag("xmpMM:History:When"),
    Property::bag("xmpMM:History:SoftwareAgent"),
];
/// `JempboxExtractor.MAX_EVENT_HISTORY_IN_XMPMM`.
const MAXIMUM_HISTORY_EVENTS: usize = 1024;
/// `TikaCoreProperties.TIKA_META_EXCEPTION_EMBEDDED_STREAM`.
const EMBEDDED_STREAM_EXCEPTION: Property =
    Property::bag("X-TIKA:EXCEPTION:embedded_stream_exception");

/// `PDMetadataExtractor.extract(catalog.getMetadata(), metadata, context)`.
pub(super) fn extract(
    pdf: &Pdf<'_>,
    metadata: &mut Metadata,
    charsets: &dyn JavaCharsets,
) -> PdfResult<()> {
    let Some(Object::Stream(stream)) =
        lookup::item(pdf.objects, pdf.catalog.dictionary(), "Metadata")?
    else {
        metadata.set(&names::HAS_XMP, "false");
        return Ok(());
    };
    metadata.set(&names::HAS_XMP, "true");
    // `loadDOM`: `exportXMPMetadata`, then `buildDOM`.
    let bytes = match decode_stream(&stream, pdf.objects) {
        Ok(bytes) => bytes,
        Err(PdfError::Io(message)) => {
            add(metadata, &EMBEDDED_STREAM_EXCEPTION, &message)?;
            return Ok(());
        }
        Err(other) => return Err(other),
    };
    let dom = match Dom::parse(&bytes, charsets) {
        Ok(dom) => dom,
        Err(dom::Failure::Parse(error)) => return record(metadata, error),
        Err(dom::Failure::Unsupported(reason)) => return Err(PdfError::Unsupported(reason)),
    };
    if let Some(dublin_core) = schema_by_class(&dom, Class::DublinCore) {
        multilingual(metadata, &DESCRIPTION, &dublin_core)?;
        list_items(metadata, &CONTRIBUTOR, &dublin_core)?;
        list_items(metadata, &names::CREATOR, &dublin_core)?;
        multilingual(metadata, &TITLE, &dublin_core)?;
    }
    if let Some(basic) = schema_by_class(&dom, Class::Basic) {
        extract_basic(metadata, &basic)?;
    }
    if let Some(pdf_schema) = schema_by_class(&dom, Class::Pdf) {
        set_text(
            metadata,
            &PRODUCER,
            pdf_schema.text_property(&pdf_schema.name("Producer")),
        )?;
        set_text(
            metadata,
            &names::KEYWORDS,
            pdf_schema.text_property(&pdf_schema.name("Keywords")),
        )?;
        set_text(
            metadata,
            &names::PDF_VERSION,
            pdf_schema.text_property(&pdf_schema.name("PDFVersion")),
        )?;
    }
    if let Some(media) = schema_by_class(&dom, Class::MediaManagement) {
        extract_media_management(metadata, &media)?;
    }
    if let Some(identification) = schema_by_class(&dom, Class::PdfaIdentification) {
        extract_pdfa(metadata, &identification)?;
    }
    Ok(())
}

/// `loadDOM`'s catch: an `IOException` or `SAXException` is recorded
/// (`EmbeddedDocumentUtil.recordException`) and there is no DOM; a
/// `RuntimeException` escapes.
fn record(metadata: &mut Metadata, error: SaxError) -> PdfResult<()> {
    match error {
        SaxError::Parse(message) => add(metadata, &names::EXCEPTION_WARNING, &message),
        SaxError::Other(message)
            if message.starts_with("IOException")
                || message.starts_with("UnsupportedEncodingException") =>
        {
            add(metadata, &names::EXCEPTION_WARNING, &message)
        }
        SaxError::Other(message) => Err(PdfError::Runtime(message)),
        SaxError::Undecidable(cause, reason) => Err(PdfError::Undecidable(cause, reason)),
        SaxError::Handler(_) => Err(PdfError::Unsupported(
            "a DOM build the handler stopped".to_owned(),
        )),
    }
}

/// `Metadata.add(Property, String)`.
fn add(metadata: &mut Metadata, property: &Property, value: &str) -> PdfResult<()> {
    metadata
        .add(property, value)
        .map_err(|error| PdfError::Runtime(format!("PropertyTypeException: {}", error.name)))
}

/// `extractMultilingualItems(metadata, property, null, schema)`: each
/// language's value, stopping after the first for a single-valued
/// property.
fn multilingual(
    metadata: &mut Metadata,
    property: &Property,
    schema: &Schema<'_>,
) -> PdfResult<()> {
    for language in schema.languages(property.name) {
        let Some(value) = schema.language_property(property.name, &language) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        add_property(metadata, property, Some(&value))?;
        if !property.multi_valued {
            return Ok(());
        }
    }
    Ok(())
}

/// `extractDublinCoreListItems`: the bag, else the sequence.
fn list_items(metadata: &mut Metadata, property: &Property, schema: &Schema<'_>) -> PdfResult<()> {
    let items = schema
        .bag_list(property.name)
        .or_else(|| schema.sequence_list(property.name));
    for item in items.unwrap_or_default() {
        add_property(metadata, property, Some(&item))?;
    }
    Ok(())
}

/// `setNotNull(property, String)`: sets a non-blank value unless the
/// property has one.
fn set_text(metadata: &mut Metadata, property: &Property, value: Option<String>) -> PdfResult<()> {
    if metadata.get(property.name).is_none()
        && let Some(value) = value
        && !java_trim(&value).is_empty()
    {
        let decoded = decode(&value)?;
        metadata.set(property, decoded);
    }
    Ok(())
}

/// `setNotNull(property, Calendar)` of a date property, whose
/// `IOException` Tika swallows.
fn set_date(metadata: &mut Metadata, property: &Property, text: Option<&str>) -> PdfResult<()> {
    match date::to_calendar(text) {
        Ok(Some(date)) if metadata.get(property.name).is_none() => {
            metadata.set(property, &date);
            Ok(())
        }
        Ok(_) | Err(Failure::Io) => Ok(()),
        Err(Failure::Unsupported(error)) => Err(error),
    }
}

/// `extractBasic`.
fn extract_basic(metadata: &mut Metadata, basic: &Schema<'_>) -> PdfResult<()> {
    let text = |local: &str| basic.text_property(&basic.name(local));
    set_text(metadata, &names::CREATOR_TOOL, text("CreatorTool"))?;
    set_text(metadata, &DUBLIN_CORE_TITLE, text("Title"))?;
    set_text(
        metadata,
        &Property::bag("xmp:About"),
        basic.text_property("rdf:about"),
    )?;
    set_text(metadata, &Property::text("xmp:Label"), text("Label"))?;
    set_date(metadata, &CREATE_DATE, text("CreateDate").as_deref())?;
    set_date(metadata, &MODIFY_DATE, text("ModifyDate").as_deref())?;
    set_date(metadata, &METADATA_DATE, text("MetadataDate").as_deref())?;
    for identifier in basic
        .bag_list(&basic.name("Identifier"))
        .unwrap_or_default()
    {
        add(metadata, &IDENTIFIER, &identifier)?;
    }
    for advisory in basic.bag_list(&basic.name("Advisory")).unwrap_or_default() {
        add(metadata, &ADVISORY, &advisory)?;
    }
    set_text(metadata, &Property::text("xmp:NickName"), text("Nickname"))?;
    let rating = Property::text("xmp:Rating");
    if let Some(value) = basic.integer_property(&basic.name("Rating"))?
        && metadata.get(rating.name).is_none()
    {
        metadata.set(&rating, &value.to_string());
    }
    Ok(())
}

/// `JempboxExtractor.extractXMPMM`.
fn extract_media_management(metadata: &mut Metadata, media: &Schema<'_>) -> PdfResult<()> {
    let set_once = |metadata: &mut Metadata, property: &Property, value: Option<String>| {
        if let Some(value) = value
            && metadata.get(property.name).is_none()
        {
            return add(metadata, property, &value);
        }
        Ok(())
    };
    set_once(
        metadata,
        &DOCUMENT_IDENTIFIER,
        media.text_property(&media.name("DocumentID")),
    )?;
    let derived = media
        .element(&media.name("DerivedFrom"))
        .or_else(|| media.element("xmpMM:RenditionOf"));
    if let Some(derived) = derived {
        set_once(
            metadata,
            &DERIVED_DOCUMENT,
            media.child_value(derived, "stRef:documentID"),
        )?;
        set_once(
            metadata,
            &DERIVED_INSTANCE,
            media.child_value(derived, "stRef:instanceID"),
        )?;
    }
    let mut added = 0;
    for event in media
        .event_sequence(&media.name("History"))
        .unwrap_or_default()
    {
        if added >= MAXIMUM_HISTORY_EVENTS {
            break;
        }
        if history_event(metadata, media, event)? {
            added += 1;
        }
    }
    Ok(())
}

/// One `ResourceEvent` of the history: whether it was added.
fn history_event(metadata: &mut Metadata, media: &Schema<'_>, event: usize) -> PdfResult<bool> {
    // The getters run in order until one throws a `NullPointerException`
    // (a missing element) or `getWhen` an `IOException`.
    let mut values: [Option<String>; 4] = [None, None, None, None];
    'getters: {
        let Some(instance) = media.child_value(event, "stEvt:instanceID") else {
            break 'getters;
        };
        values[0] = Some(instance);
        let Some(action) = media.child_value(event, "stEvt:action") else {
            break 'getters;
        };
        values[1] = Some(action);
        let Some(when) = media.child_value(event, "stEvt:when") else {
            break 'getters;
        };
        match date::to_calendar(Some(&when)) {
            Ok(date) => values[2] = date,
            Err(Failure::Io) => break 'getters,
            Err(Failure::Unsupported(error)) => return Err(error),
        }
        values[3] = media.child_value(event, "stEvt:softwareAgent");
    }
    let [instance, action, when, agent] = values;
    let Some(instance) = instance.filter(|instance| !java_trim(instance).is_empty()) else {
        return Ok(false);
    };
    add(metadata, &HISTORY[0], &instance)?;
    add(metadata, &HISTORY[1], &action.unwrap_or_default())?;
    add(metadata, &HISTORY[2], &when.unwrap_or_default())?;
    add(metadata, &HISTORY[3], &agent.unwrap_or_default())?;
    Ok(true)
}

/// The `PDF/A` identification schema.
fn extract_pdfa(metadata: &mut Metadata, identification: &Schema<'_>) -> PdfResult<()> {
    let part = identification.integer_property(&identification.name("part"))?;
    if let Some(part) = part {
        metadata.set(&Property::text("pdfaid:part"), &part.to_string());
    }
    if let Some(conformance) = identification.text_property(&identification.name("conformance")) {
        metadata.set(&Property::text("pdfaid:conformance"), &conformance);
        let part = part.map_or_else(|| "null".to_owned(), |part| part.to_string());
        let version = format!("A-{part}{}", conformance.to_lowercase());
        metadata.set(&Property::text("pdfa:PDFVersion"), &version);
        metadata.add_name(
            "dc:format",
            &format!("application/pdf; version=\"{version}\""),
        );
    }
    Ok(())
}
