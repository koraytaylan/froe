//! What the pinned image's Oak extracts from a binary on the synchronous
//! path, where froe can say without running Tika.
//!
//! `oak-search` 1.90.0 `FulltextBinaryTextExtractor.newBinary` takes the
//! gating node's `jcr:mimeType` (`getString`, so a single `STRING`), maps it
//! through the definition's `tika/mimeTypes`, and indexes nothing unless
//! `MediaType.parse` of it is one of the parser's supported types and not
//! one the Tika configuration hands to `EmptyParser`. Otherwise it parses
//! the blob with an `AutoDetectParser` over Oak's own `tika-config.xml` into
//! a `WriteOutContentHandler` limited to `maxExtractLength`, and indexes the
//! text — or `TextExtractionError` from any exception but the write limit.
//!
//! The parser set is what Tika 1.28.5 instantiates beside the image's other
//! bundles (`org.apache.sling.starter` 14, `oak_tar` feature): `tika-core`
//! and `tika-parsers` with `pdfbox` but no POI, no `juniversalchardet` and
//! no `TagSoup`. [`SUPPORTED`] is `AutoDetectParser.getSupportedTypes` replayed
//! over exactly those jars, with the leaf parser each type reaches. Three
//! outcomes follow from it without parsing anything:
//!
//! * **nothing** for a type outside the set, or one the configuration's
//!   `EmptyParser` lists (`getNonIndexedMediaTypes` compares the listed
//!   strings unnormalized, so `application/gzip` and
//!   `image/vnd.microsoft.icon` — the canonical forms of the listed
//!   `application/x-gzip` and `image/x-icon` — are **not** excluded);
//! * **`TextExtractionError`** for an empty blob (`AutoDetectParser` throws
//!   `ZeroByteFileException`), and for `text/plain`, `text/csv` and
//!   `text/tsv` when the first 8 KiB carry no HTML `meta … charset`:
//!   `TextAndCSVParser` must detect the encoding, and of its detectors the
//!   ICU one needs POI's `IOUtils` and the universal one `juniversalchardet`,
//!   neither in the image, so only `HtmlEncodingDetector` can answer;
//! * **the empty XHTML document's newlines** for the two `EmptyParser` types
//!   above: one per element `XHTMLContentHandler` ends with a newline — seven,
//!   eight when `jcr:data`'s node declares `jcr:encoding` (one more `meta`).
//!
//! Every other supported type needs its parser's own output, which froe does
//! not reproduce: that is a refusal naming the parser.

use std::collections::BTreeMap;

use crate::content::node::NodeState;
use crate::index::lucene::documents::config_util::Reader;
use crate::index::{IndexResult, children_in_tree_order};

/// The leaf parser of every type `AutoDetectParser.getSupportedTypes`
/// answers in the image, with `tika.parser.` dropped from the class name.
pub const SUPPORTED: &[(&str, &str)] = &[
    ("application/applefile", "apple.AppleSingleFileParser"),
    ("application/chm", "chm.ChmParser"),
    ("application/dif+xml", "dif.DIFParser"),
    ("application/gzip", "EmptyParser"),
    ("application/java-vm", "asm.ClassParser"),
    ("application/mbox", "mbox.MboxParser"),
    (
        "application/onenote; format=one",
        "microsoft.onenote.OneNoteParser",
    ),
    ("application/pdf", "pdf.PDFParser"),
    ("application/psd", "EmptyParser"),
    ("application/rtf", "rtf.RTFParser"),
    (
        "application/vnd.adobe.indesign-idml-package",
        "indesign.IDMLParser",
    ),
    ("application/vnd.mif", "mif.MIFParser"),
    (
        "application/vnd.ms-excel.sheet.2",
        "microsoft.OldExcelParser",
    ),
    (
        "application/vnd.ms-excel.sheet.3",
        "microsoft.OldExcelParser",
    ),
    (
        "application/vnd.ms-excel.sheet.4",
        "microsoft.OldExcelParser",
    ),
    (
        "application/vnd.ms-excel.workspace.3",
        "microsoft.OldExcelParser",
    ),
    (
        "application/vnd.ms-excel.workspace.4",
        "microsoft.OldExcelParser",
    ),
    ("application/vnd.ms-htmlhelp", "chm.ChmParser"),
    (
        "application/vnd.ms-spreadsheetml",
        "microsoft.xml.SpreadsheetMLParser",
    ),
    ("application/vnd.ms-tnef", "microsoft.TNEFParser"),
    (
        "application/vnd.ms-word2006ml",
        "microsoft.ooxml.xwpf.ml2006.Word2006MLParser",
    ),
    ("application/vnd.ms-wordml", "microsoft.xml.WordMLParser"),
    (
        "application/vnd.oasis.opendocument.chart",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.chart-template",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.flat.presentation",
        "odf.FlatOpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.flat.spreadsheet",
        "odf.FlatOpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.flat.text",
        "odf.FlatOpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.formula",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.formula-template",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.graphics",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.graphics-template",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.image",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.image-template",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.presentation",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.presentation-template",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.spreadsheet",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.spreadsheet-template",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.text",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.text-master",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.text-template",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.text-web",
        "odf.OpenDocumentParser",
    ),
    (
        "application/vnd.oasis.opendocument.tika.flat.document",
        "odf.FlatOpenDocumentParser",
    ),
    ("application/vnd.sun.xml.writer", "odf.OpenDocumentParser"),
    (
        "application/vnd.wordperfect; version=5.0",
        "wordperfect.WordPerfectParser",
    ),
    (
        "application/vnd.wordperfect; version=5.1",
        "wordperfect.WordPerfectParser",
    ),
    (
        "application/vnd.wordperfect; version=6.x",
        "wordperfect.WordPerfectParser",
    ),
    ("application/x-archive", "EmptyParser"),
    ("application/x-bzip", "EmptyParser"),
    ("application/x-bzip2", "EmptyParser"),
    ("application/x-chm", "chm.ChmParser"),
    ("application/x-coredump", "executable.ExecutableParser"),
    ("application/x-cpio", "EmptyParser"),
    ("application/x-dbf", "dbf.DBFParser"),
    ("application/x-elf", "executable.ExecutableParser"),
    ("application/x-executable", "executable.ExecutableParser"),
    ("application/x-fictionbook+xml", "xml.FictionBookParser"),
    (
        "application/x-font-adobe-metric",
        "font.AdobeFontMetricParser",
    ),
    ("application/x-font-ttf", "font.TrueTypeParser"),
    ("application/x-grib2", "grib.GribParser"),
    ("application/x-gtar", "EmptyParser"),
    ("application/x-hdf", "hdf.HDFParser"),
    ("application/x-isatab", "isatab.ISArchiveParser"),
    ("application/x-maker", "mif.MIFParser"),
    ("application/x-midi", "audio.MidiParser"),
    ("application/x-ms-owner", "microsoft.MSOwnerFileParser"),
    ("application/x-msdownload", "executable.ExecutableParser"),
    ("application/x-netcdf", "netcdf.NetCDFParser"),
    ("application/x-object", "executable.ExecutableParser"),
    ("application/x-photoshop", "EmptyParser"),
    (
        "application/x-quattro-pro; version=9",
        "wordperfect.QuattroProParser",
    ),
    ("application/x-sharedlib", "executable.ExecutableParser"),
    ("application/x-tar", "EmptyParser"),
    ("application/x-tnef", "microsoft.TNEFParser"),
    ("application/x-xliff+xml", "xliff.XLIFF12Parser"),
    ("application/x-xliff+zip", "xliff.XLZParser"),
    ("application/xml", "xml.DcXMLParser"),
    ("application/zip", "EmptyParser"),
    ("audio/basic", "audio.AudioParser"),
    ("audio/midi", "audio.MidiParser"),
    ("audio/mpeg", "mp3.Mp3Parser"),
    ("audio/vnd.wave", "audio.AudioParser"),
    ("audio/x-aiff", "audio.AudioParser"),
    ("image/bmp", "EmptyParser"),
    ("image/bpg", "image.BPGParser"),
    ("image/gif", "EmptyParser"),
    ("image/heic", "image.HeifParser"),
    ("image/heic-sequence", "image.HeifParser"),
    ("image/heif", "image.HeifParser"),
    ("image/heif-sequence", "image.HeifParser"),
    ("image/icns", "image.ICNSParser"),
    ("image/jpeg", "EmptyParser"),
    ("image/png", "EmptyParser"),
    ("image/psd", "EmptyParser"),
    ("image/svg+xml", "xml.DcXMLParser"),
    ("image/tiff", "EmptyParser"),
    ("image/vnd.adobe.photoshop", "EmptyParser"),
    ("image/vnd.microsoft.icon", "EmptyParser"),
    ("image/vnd.wap.wbmp", "EmptyParser"),
    ("image/webp", "image.WebPParser"),
    ("image/x-bpg", "image.BPGParser"),
    ("image/x-xcf", "EmptyParser"),
    ("text/csv", "csv.TextAndCSVParser"),
    ("text/plain", "csv.TextAndCSVParser"),
    ("text/tsv", "csv.TextAndCSVParser"),
    ("text/vnd.iptc.anpa", "iptc.IptcAnpaParser"),
    ("video/mpeg", "external.ExternalParser"),
    ("video/x-flv", "video.FLVParser"),
    ("video/x-msvideo", "external.ExternalParser"),
];

/// The `<mime>` strings Oak's `tika-config.xml` hands to `EmptyParser`,
/// which `getNonIndexedMediaTypes` excludes as written.
const NON_INDEXED: &[&str] = &[
    "application/x-archive",
    "application/x-bzip",
    "application/x-bzip2",
    "application/x-cpio",
    "application/x-gtar",
    "application/x-gzip",
    "application/x-tar",
    "application/zip",
    "image/bmp",
    "image/gif",
    "image/jpeg",
    "image/png",
    "image/tiff",
    "image/vnd.wap.wbmp",
    "image/x-icon",
    "image/x-xcf",
    "application/photoshop",
    "application/psd",
    "application/x-photoshop",
    "image/psd",
    "image/vnd.adobe.photoshop",
    "image/x-psd",
];

/// The types `TextAndCSVParser` takes.
const DETECTED_TEXT: &[&str] = &["text/plain", "text/csv", "text/tsv"];

/// How far `HtmlEncodingDetector` reads.
const HTML_DETECTION_LIMIT: usize = 8192;

/// `FulltextBinaryTextExtractor.TEXT_EXTRACTION_ERROR`.
const TEXT_EXTRACTION_ERROR: &str = "TextExtractionError";

/// What one binary yields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extraction {
    /// No value at all.
    Nothing,
    /// This stored `:fulltext` value.
    Text(String),
    /// A parse froe does not reproduce, and why.
    Refused(String),
}

/// The definition's side of the extraction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageTika {
    mappings: BTreeMap<String, String>,
    custom_configuration: bool,
    write_limit: i32,
}

/// One binary value, as the extraction sees it.
pub struct Binary<'content> {
    /// Its length, when froe knows it.
    pub length: Option<u64>,
    /// Its content, when froe can read it.
    pub content: &'content dyn Fn() -> Option<Vec<u8>>,
}

impl ImageTika {
    /// Reads `tika/config.xml`, `tika/mimeTypes`, `tika/maxExtractLength`
    /// and `maxFieldLength` from the definition.
    ///
    /// # Errors
    ///
    /// Propagates the reads.
    pub fn for_definition(definition: &NodeState<'_>, definition_path: &str) -> IndexResult<Self> {
        // Every read is `IndexDefinition`'s constructor's, converted as
        // `ConfigUtil` converts (`config_util`).
        let reader = Reader::constructor(definition_path);
        let tika = definition.child_node("tika")?;
        let mut mappings = BTreeMap::new();
        let mut custom_configuration = false;
        let mut length = -10_i32;
        if let Some(tika) = &tika {
            custom_configuration = tika.child_node("config.xml")?.is_some();
            if let Some(types) = tika.child_node("mimeTypes")? {
                for (name, child) in children_in_tree_order(&types)? {
                    for (sub_name, sub_child) in children_in_tree_order(&child)? {
                        if let Some(mapped) = sub_child.property("mappedType")? {
                            mappings.insert(
                                format!("{name}/{sub_name}"),
                                reader.direct_string(&sub_child, &mapped)?,
                            );
                        }
                    }
                }
            }
            length = reader.int(tika, "maxExtractLength", length)?;
        }
        let field_length = reader.int(definition, "maxFieldLength", 10_000)?;
        // `determineMaxExtractLength`, in Java `int` arithmetic.
        let write_limit = if length < 0 {
            length.wrapping_neg().wrapping_mul(field_length)
        } else {
            length
        };
        Ok(Self {
            mappings,
            custom_configuration,
            write_limit,
        })
    }

    /// What Oak indexes for one binary whose gating node declares `mime`
    /// (its strict `STRING` `jcr:mimeType`); `encoded` is whether the
    /// property is `jcr:data` and that node declares a `STRING`
    /// `jcr:encoding`.
    #[must_use]
    pub fn extract(&self, mime: Option<&str>, encoded: bool, binary: &Binary<'_>) -> Extraction {
        let Some(mime) = mime else {
            return Extraction::Nothing;
        };
        if self.custom_configuration {
            return Extraction::Refused(
                "the definition carries its own Tika configuration (tika/config.xml)".to_owned(),
            );
        }
        let mapped = self.mappings.get(mime).map_or(mime, String::as_str);
        let Some((kind, subtype)) = mapped.split_once('/') else {
            return Extraction::Nothing;
        };
        if !simple_name(kind) || !simple_name(subtype) {
            return Extraction::Refused(format!(
                "its jcr:mimeType {mapped:?} goes through MediaType.parse's full grammar"
            ));
        }
        if NON_INDEXED.contains(&mapped) {
            return Extraction::Nothing;
        }
        let Some((_, parser)) = SUPPORTED.iter().find(|(name, _)| *name == mapped) else {
            return Extraction::Nothing;
        };
        match binary.length {
            Some(0) => return Extraction::Text(TEXT_EXTRACTION_ERROR.to_owned()),
            Some(_) => {}
            None => {
                return Extraction::Refused(format!(
                    "{mapped} goes to {parser}, and the binary's length is unknown"
                ));
            }
        }
        if *parser == "EmptyParser" {
            let newlines = 7 + usize::from(encoded);
            let written = match usize::try_from(self.write_limit) {
                Ok(limit) => newlines.min(limit),
                Err(_) if self.write_limit == -1 => newlines,
                Err(_) => {
                    return Extraction::Refused(format!(
                        "maxExtractLength resolves to {}, which WriteOutContentHandler does not \
                         bound as a limit",
                        self.write_limit
                    ));
                }
            };
            return Extraction::Text("\n".repeat(written));
        }
        if DETECTED_TEXT.contains(&mapped) {
            return match (binary.content)() {
                Some(content) if !declares_charset(&content) => {
                    Extraction::Text(TEXT_EXTRACTION_ERROR.to_owned())
                }
                Some(_) => Extraction::Refused(format!(
                    "{mapped} goes to {parser}, and the binary names its charset in an HTML meta \
                     element, which HtmlEncodingDetector reads"
                )),
                None => Extraction::Refused(format!(
                    "{mapped} goes to {parser}, and froe cannot read the binary's content"
                )),
            };
        }
        Extraction::Refused(format!("{mapped} goes to Tika's {parser}"))
    }
}

/// `MediaType.isSimpleName`.
fn simple_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| matches!(byte, b'-' | b'+' | b'.' | b'_' | b'0'..=b'9' | b'a'..=b'z'))
}

/// Whether `HtmlEncodingDetector` could find a charset: a `meta` and a
/// `charset` anywhere in the bytes it reads, ignoring case. A superset of
/// what its patterns accept, so froe never claims a detection failure Oak
/// would not meet.
fn declares_charset(content: &[u8]) -> bool {
    let head = &content[..content.len().min(HTML_DETECTION_LIMIT)];
    let lower: Vec<u8> = head.iter().map(u8::to_ascii_lowercase).collect();
    let contains = |needle: &[u8]| lower.windows(needle.len()).any(|window| window == needle);
    contains(b"meta") && contains(b"charset")
}

#[cfg(test)]
mod tests {
    use super::{Binary, Extraction, ImageTika};

    fn image() -> ImageTika {
        ImageTika {
            mappings: std::collections::BTreeMap::new(),
            custom_configuration: false,
            write_limit: 100_000,
        }
    }

    fn extract(mime: &str, encoded: bool, content: &'static [u8]) -> Extraction {
        let read = || Some(content.to_vec());
        image().extract(
            Some(mime),
            encoded,
            &Binary {
                length: Some(content.len() as u64),
                content: &read,
            },
        )
    }

    #[test]
    fn the_images_tika_answers_without_parsing() {
        let marker = Extraction::Text("TextExtractionError".to_owned());
        assert_eq!(extract("text/plain", false, b"hello"), marker);
        assert_eq!(extract("text/csv", true, b"a,b\nc,d"), marker);
        assert_eq!(extract("application/pdf", false, b""), marker);
        assert_eq!(
            extract("text/html", false, b"<p>x</p>"),
            Extraction::Nothing
        );
        assert_eq!(extract("image/png", false, b"x"), Extraction::Nothing);
        assert_eq!(
            extract("application/x-gzip", false, b"x"),
            Extraction::Nothing
        );
        assert_eq!(
            extract("application/gzip", false, b"xyz"),
            Extraction::Text("\n".repeat(7))
        );
        assert_eq!(
            extract("image/vnd.microsoft.icon", true, b"xyz"),
            Extraction::Text("\n".repeat(8))
        );
        assert!(matches!(
            extract("application/pdf", false, b"%PDF"),
            Extraction::Refused(reason) if reason.contains("pdf.PDFParser")
        ));
        assert!(matches!(
            extract("text/plain", false, b"<meta charset=\"UTF-8\"> hi"),
            Extraction::Refused(_)
        ));
        assert!(matches!(
            extract("Text/Plain", false, b"x"),
            Extraction::Refused(_)
        ));
        assert_eq!(
            image().extract(
                None,
                false,
                &Binary {
                    length: Some(1),
                    content: &|| None
                }
            ),
            Extraction::Nothing
        );
    }
}
