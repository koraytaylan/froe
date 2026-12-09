//! The Tika 1.28.5 `Property` constants `PDFParser` and `AbstractPDF2XHTML`
//! write (`tika-core` `org.apache.tika.metadata`): names and whether each
//! name takes several values, which decides what `add` does.

use crate::tika::metadata::Property;

/// `PDF.IS_ENCRYPTED`.
pub(super) const IS_ENCRYPTED: Property = Property::text("pdf:encrypted");
/// `PDF.HAS_XFA`.
pub(super) const HAS_XFA: Property = Property::text("pdf:hasXFA");
/// `PDF.HAS_XMP`.
pub(super) const HAS_XMP: Property = Property::text("pdf:hasXMP");
/// `PDF.HAS_MARKED_CONTENT`.
pub(super) const HAS_MARKED_CONTENT: Property = Property::text("pdf:hasMarkedContent");
/// `PDF.HAS_ACROFORM_FIELDS`.
pub(super) const HAS_ACROFORM_FIELDS: Property = Property::text("pdf:hasAcroFormFields");
/// `PDF.PDF_VERSION`.
pub(super) const PDF_VERSION: Property = Property::text("pdf:PDFVersion");
/// `PDF.PDF_EXTENSION_VERSION`.
pub(super) const PDF_EXTENSION_VERSION: Property = Property::text("pdf:PDFExtensionVersion");
/// `PDF.CHARACTERS_PER_PAGE`, an integer sequence.
pub(super) const CHARACTERS_PER_PAGE: Property = Property::bag("pdf:charsPerPage");
/// `PDF.UNMAPPED_UNICODE_CHARS_PER_PAGE`, an integer sequence.
pub(super) const UNMAPPED_CHARACTERS_PER_PAGE: Property =
    Property::bag("pdf:unmappedUnicodeCharsPerPage");
/// `PagedText.N_PAGES`.
pub(super) const PAGE_COUNT: Property = Property::text("xmpTPg:NPages");
/// `TikaCoreProperties.TIKA_META_EXCEPTION_WARNING`.
pub(super) const EXCEPTION_WARNING: Property = Property::bag("X-TIKA:EXCEPTION:warn");

/// The eight `AccessPermissions` names, in the order `extractMetadata`
/// sets them.
pub(super) const ACCESS_PERMISSIONS: [Property; 8] = [
    Property::text("access_permission:extract_for_accessibility"),
    Property::text("access_permission:extract_content"),
    Property::text("access_permission:assemble_document"),
    Property::text("access_permission:fill_in_form"),
    Property::bag("access_permission:can_modify"),
    Property::text("access_permission:modify_annotations"),
    Property::text("access_permission:can_print"),
    Property::text("access_permission:can_print_degraded"),
];

/// `PDF.DOC_INFO_TITLE`.
pub(super) const DOC_INFO_TITLE: Property = Property::text("pdf:docinfo:title");
/// `PDF.DOC_INFO_CREATOR`.
pub(super) const DOC_INFO_CREATOR: Property = Property::text("pdf:docinfo:creator");
/// `PDF.DOC_INFO_CREATOR_TOOL`.
pub(super) const DOC_INFO_CREATOR_TOOL: Property = Property::text("pdf:docinfo:creator_tool");
/// `PDF.DOC_INFO_KEY_WORDS`.
pub(super) const DOC_INFO_KEY_WORDS: Property = Property::text("pdf:docinfo:keywords");
/// `PDF.DOC_INFO_PRODUCER`.
pub(super) const DOC_INFO_PRODUCER: Property = Property::text("pdf:docinfo:producer");
/// `PDF.DOC_INFO_SUBJECT`.
pub(super) const DOC_INFO_SUBJECT: Property = Property::text("pdf:docinfo:subject");
/// `PDF.DOC_INFO_TRAPPED`.
pub(super) const DOC_INFO_TRAPPED: Property = Property::text("pdf:docinfo:trapped");
/// `PDF.DOC_INFO_CREATED`.
pub(super) const DOC_INFO_CREATED: Property = Property::text("pdf:docinfo:created");
/// `PDF.DOC_INFO_MODIFICATION_DATE`.
pub(super) const DOC_INFO_MODIFICATION_DATE: Property = Property::text("pdf:docinfo:modified");

/// `TikaCoreProperties.CREATOR`: `dc:creator` with `meta:author`,
/// `creator` and `Author`, all bags.
pub(super) const CREATOR: Property = Property::composite(
    Property::bag("dc:creator"),
    &[
        Property::bag("meta:author"),
        Property::bag("creator"),
        Property::bag("Author"),
    ],
);
/// `TikaCoreProperties.CREATOR_TOOL` (`XMP.CREATOR_TOOL`).
pub(super) const CREATOR_TOOL: Property = Property::text("xmp:CreatorTool");
/// `TikaCoreProperties.KEYWORDS`: `dc:subject` with `meta:keyword`,
/// `Keywords` and `subject`, all bags.
pub(super) const KEYWORDS: Property = Property::composite(
    Property::bag("dc:subject"),
    &[
        Property::bag("meta:keyword"),
        Property::bag("Keywords"),
        Property::bag("subject"),
    ],
);
/// `TikaCoreProperties.TRANSITION_SUBJECT_TO_OO_SUBJECT`: `cp:subject`
/// with `subject`.
pub(super) const TRANSITION_SUBJECT: Property =
    Property::composite(Property::text("cp:subject"), &[Property::text("subject")]);
/// The deprecated `created` date `PDFParser` still writes.
pub(super) const DEPRECATED_CREATED: Property = Property::text("created");
/// `TikaCoreProperties.CREATED`.
pub(super) const CREATED: Property = Property::composite(
    Property::text("dcterms:created"),
    &[
        Property::text("meta:creation-date"),
        Property::text("Creation-Date"),
    ],
);
/// `Metadata.LAST_MODIFIED` (`HttpHeaders`).
pub(super) const LAST_MODIFIED: Property = Property::text("Last-Modified");
/// `TikaCoreProperties.MODIFIED`.
pub(super) const MODIFIED: Property = Property::composite(
    Property::text("dcterms:modified"),
    &[
        Property::text("date"),
        Property::text("meta:save-date"),
        Property::text("Last-Save-Date"),
        Property::text("modified"),
        Property::text("Last-Modified"),
    ],
);
/// `TikaCoreProperties.LANGUAGE`.
pub(super) const LANGUAGE: Property =
    Property::composite(Property::text("dc:language"), &[Property::text("language")]);

/// `PDF.PDF_DOC_INFO_CUSTOM_PREFIX`.
pub(super) const CUSTOM_PREFIX: &str = "pdf:docinfo:custom:";
