//! What the pinned image's Oak extracts from a binary on the synchronous
//! path: which binaries Oak extracts at all, and with what limit.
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
//! no `TagSoup`. [`SUPPORTED`] is `AutoDetectParser.getSupportedTypes` as
//! the image's own JVM answers it, through `oak-lucene`'s `OSGi` wiring and
//! Oak's `tika-config.xml` (read by the `content_edit` interop phase's
//! probe), with the leaf parser each type reaches: the external GDAL
//! parser's types included, the external video parser's absent. Three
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
//! Every other supported type is parsed: [`super::extraction`] runs Oak's
//! `newBinary` over the property, through `crate::tika_text` and
//! `crate::tika`.

use std::collections::BTreeMap;

use crate::content::node::NodeState;
use crate::index::lucene::documents::config_util::Reader;
use crate::index::{IndexResult, children_in_tree_order};

/// The leaf parser of every type `AutoDetectParser.getSupportedTypes`
/// answers in the image, with `tika.parser.` dropped from the class name.
pub const SUPPORTED: &[(&str, &str)] = &[
    ("application/aaigrid", "gdal.GDALParser"),
    ("application/aig", "gdal.GDALParser"),
    ("application/applefile", "apple.AppleSingleFileParser"),
    ("application/chm", "chm.ChmParser"),
    ("application/dif+xml", "dif.DIFParser"),
    ("application/dted", "gdal.GDALParser"),
    ("application/elas", "gdal.GDALParser"),
    ("application/fits", "gdal.GDALParser"),
    ("application/geotopic", "geo.topic.GeoParser"),
    ("application/gff", "gdal.GDALParser"),
    ("application/grass-ascii-grid", "gdal.GDALParser"),
    ("application/gzip", "EmptyParser"),
    ("application/java-vm", "asm.ClassParser"),
    ("application/jaxa-pal-sar", "gdal.GDALParser"),
    ("application/jdem", "gdal.GDALParser"),
    ("application/leveller", "gdal.GDALParser"),
    ("application/mbox", "mbox.MboxParser"),
    (
        "application/onenote; format=one",
        "microsoft.onenote.OneNoteParser",
    ),
    ("application/pcisdk", "gdal.GDALParser"),
    ("application/pdf", "pdf.PDFParser"),
    ("application/psd", "EmptyParser"),
    ("application/rtf", "rtf.RTFParser"),
    ("application/sdts-raster", "gdal.GDALParser"),
    ("application/terragen", "gdal.GDALParser"),
    ("application/timestamped-data", "crypto.TSDParser"),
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
    ("application/vrt", "gdal.GDALParser"),
    ("application/x-ace2", "gdal.GDALParser"),
    ("application/x-archive", "EmptyParser"),
    ("application/x-bag", "gdal.GDALParser"),
    ("application/x-blx", "gdal.GDALParser"),
    ("application/x-bt", "gdal.GDALParser"),
    ("application/x-bzip", "EmptyParser"),
    ("application/x-bzip2", "EmptyParser"),
    ("application/x-cappi", "gdal.GDALParser"),
    ("application/x-chm", "chm.ChmParser"),
    ("application/x-coasp", "gdal.GDALParser"),
    ("application/x-coredump", "executable.ExecutableParser"),
    ("application/x-cosar", "gdal.GDALParser"),
    ("application/x-cpg", "gdal.GDALParser"),
    ("application/x-cpio", "EmptyParser"),
    ("application/x-ctable2", "gdal.GDALParser"),
    ("application/x-ctg", "gdal.GDALParser"),
    ("application/x-dbf", "dbf.DBFParser"),
    ("application/x-dipex", "gdal.GDALParser"),
    ("application/x-dods", "gdal.GDALParser"),
    ("application/x-doq1", "gdal.GDALParser"),
    ("application/x-doq2", "gdal.GDALParser"),
    ("application/x-e00-grid", "gdal.GDALParser"),
    ("application/x-ecrg-toc", "gdal.GDALParser"),
    ("application/x-elf", "executable.ExecutableParser"),
    ("application/x-envi", "gdal.GDALParser"),
    ("application/x-envi-hdr", "gdal.GDALParser"),
    ("application/x-epsilon", "gdal.GDALParser"),
    ("application/x-ers", "gdal.GDALParser"),
    ("application/x-executable", "executable.ExecutableParser"),
    ("application/x-fast", "gdal.GDALParser"),
    ("application/x-fictionbook+xml", "xml.FictionBookParser"),
    (
        "application/x-font-adobe-metric",
        "font.AdobeFontMetricParser",
    ),
    ("application/x-font-ttf", "font.TrueTypeParser"),
    ("application/x-generic-bin", "gdal.GDALParser"),
    ("application/x-geo-pdf", "gdal.GDALParser"),
    ("application/x-gmt", "gdal.GDALParser"),
    ("application/x-grib", "gdal.GDALParser"),
    ("application/x-grib2", "grib.GribParser"),
    ("application/x-gs7bg", "gdal.GDALParser"),
    ("application/x-gsag", "gdal.GDALParser"),
    ("application/x-gsbg", "gdal.GDALParser"),
    ("application/x-gsc", "gdal.GDALParser"),
    ("application/x-gtar", "EmptyParser"),
    ("application/x-gtx", "gdal.GDALParser"),
    ("application/x-gxf", "gdal.GDALParser"),
    ("application/x-hdf", "hdf.HDFParser"),
    ("application/x-http", "gdal.GDALParser"),
    ("application/x-ingr", "gdal.GDALParser"),
    ("application/x-isatab", "isatab.ISArchiveParser"),
    ("application/x-isis2", "gdal.GDALParser"),
    ("application/x-isis3", "gdal.GDALParser"),
    ("application/x-kml", "gdal.GDALParser"),
    ("application/x-kro", "gdal.GDALParser"),
    ("application/x-l1b", "gdal.GDALParser"),
    ("application/x-lan", "gdal.GDALParser"),
    ("application/x-lcp", "gdal.GDALParser"),
    ("application/x-los-las", "gdal.GDALParser"),
    ("application/x-maker", "mif.MIFParser"),
    ("application/x-map", "gdal.GDALParser"),
    ("application/x-mbtiles", "gdal.GDALParser"),
    ("application/x-midi", "audio.MidiParser"),
    ("application/x-ms-owner", "microsoft.MSOwnerFileParser"),
    ("application/x-msdownload", "executable.ExecutableParser"),
    ("application/x-msgn", "gdal.GDALParser"),
    ("application/x-ndf", "gdal.GDALParser"),
    ("application/x-netcdf", "netcdf.NetCDFParser"),
    ("application/x-ngs-geoid", "gdal.GDALParser"),
    ("application/x-ntv2", "gdal.GDALParser"),
    ("application/x-nwt-grc", "gdal.GDALParser"),
    ("application/x-nwt-grd", "gdal.GDALParser"),
    ("application/x-object", "executable.ExecutableParser"),
    ("application/x-p-aux", "gdal.GDALParser"),
    ("application/x-pcidsk", "gdal.GDALParser"),
    ("application/x-pds", "gdal.GDALParser"),
    ("application/x-photoshop", "EmptyParser"),
    ("application/x-pnm", "gdal.GDALParser"),
    ("application/x-ppi", "gdal.GDALParser"),
    (
        "application/x-quattro-pro; version=9",
        "wordperfect.QuattroProParser",
    ),
    ("application/x-r", "gdal.GDALParser"),
    ("application/x-rasterlite", "gdal.GDALParser"),
    ("application/x-rik", "gdal.GDALParser"),
    ("application/x-rmf", "gdal.GDALParser"),
    ("application/x-rpf-toc", "gdal.GDALParser"),
    ("application/x-rs2", "gdal.GDALParser"),
    ("application/x-rst", "gdal.GDALParser"),
    ("application/x-sdat", "gdal.GDALParser"),
    ("application/x-sharedlib", "executable.ExecutableParser"),
    ("application/x-snodas", "gdal.GDALParser"),
    ("application/x-srtmhgt", "gdal.GDALParser"),
    ("application/x-tar", "EmptyParser"),
    ("application/x-til", "gdal.GDALParser"),
    ("application/x-tnef", "microsoft.TNEFParser"),
    ("application/x-tsx", "gdal.GDALParser"),
    ("application/x-usgs-dem", "gdal.GDALParser"),
    ("application/x-wcs", "gdal.GDALParser"),
    ("application/x-webp", "gdal.GDALParser"),
    ("application/x-wms", "gdal.GDALParser"),
    ("application/x-xliff+xml", "xliff.XLIFF12Parser"),
    ("application/x-xliff+zip", "xliff.XLZParser"),
    ("application/x-xyz", "gdal.GDALParser"),
    ("application/x-zmap", "gdal.GDALParser"),
    ("application/xml", "xml.DcXMLParser"),
    ("application/xpm", "gdal.GDALParser"),
    ("application/zip", "EmptyParser"),
    ("audio/basic", "audio.AudioParser"),
    ("audio/midi", "audio.MidiParser"),
    ("audio/mpeg", "mp3.Mp3Parser"),
    ("audio/vnd.wave", "audio.AudioParser"),
    ("audio/x-aiff", "audio.AudioParser"),
    ("image/adrg", "gdal.GDALParser"),
    ("image/arg", "gdal.GDALParser"),
    ("image/big-gif", "gdal.GDALParser"),
    ("image/bmp", "EmptyParser"),
    ("image/bpg", "image.BPGParser"),
    ("image/bsb", "gdal.GDALParser"),
    ("image/ceos", "gdal.GDALParser"),
    ("image/eir", "gdal.GDALParser"),
    ("image/envisat", "gdal.GDALParser"),
    ("image/fit", "gdal.GDALParser"),
    ("image/fits", "gdal.GDALParser"),
    ("image/geotiff", "gdal.GDALParser"),
    ("image/gif", "EmptyParser"),
    ("image/heic", "image.HeifParser"),
    ("image/heic-sequence", "image.HeifParser"),
    ("image/heif", "image.HeifParser"),
    ("image/heif-sequence", "image.HeifParser"),
    ("image/hfa", "gdal.GDALParser"),
    ("image/icns", "image.ICNSParser"),
    ("image/ida", "gdal.GDALParser"),
    ("image/ilwis", "gdal.GDALParser"),
    ("image/jp2", "gdal.GDALParser"),
    ("image/jpeg", "EmptyParser"),
    ("image/nitf", "gdal.GDALParser"),
    ("image/png", "EmptyParser"),
    ("image/psd", "EmptyParser"),
    ("image/raster", "gdal.GDALParser"),
    ("image/sar-ceos", "gdal.GDALParser"),
    ("image/sgi", "gdal.GDALParser"),
    ("image/svg+xml", "xml.DcXMLParser"),
    ("image/tiff", "EmptyParser"),
    ("image/vnd.adobe.photoshop", "EmptyParser"),
    ("image/vnd.microsoft.icon", "EmptyParser"),
    ("image/vnd.wap.wbmp", "EmptyParser"),
    ("image/webp", "image.WebPParser"),
    ("image/x-airsar", "gdal.GDALParser"),
    ("image/x-bpg", "image.BPGParser"),
    ("image/x-dimap", "gdal.GDALParser"),
    ("image/x-fujibas", "gdal.GDALParser"),
    ("image/x-hdf5-image", "gdal.GDALParser"),
    ("image/x-jbig2", "image.ImageParser"),
    ("image/x-mff", "gdal.GDALParser"),
    ("image/x-mff2", "gdal.GDALParser"),
    ("image/x-ozi", "gdal.GDALParser"),
    ("image/x-pcraster", "gdal.GDALParser"),
    ("image/x-srp", "gdal.GDALParser"),
    ("image/x-xcf", "EmptyParser"),
    ("text/csv", "csv.TextAndCSVParser"),
    ("text/plain", "csv.TextAndCSVParser"),
    ("text/tsv", "csv.TextAndCSVParser"),
    ("text/vnd.iptc.anpa", "iptc.IptcAnpaParser"),
    ("video/x-flv", "video.FLVParser"),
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

/// What `newBinary` does with one binary property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyPlan {
    /// No value at all: no `jcr:mimeType`, or a type the parser does not
    /// support or the configuration excludes.
    Nothing,
    /// Parse every value with this setup.
    Parse {
        /// The mapped `jcr:mimeType`, as written.
        media_type: String,
        /// `MediaType.parse(media_type).toString()`.
        canonical: String,
        /// `jcr:encoding`, set only for `jcr:data`.
        encoding: Option<String>,
        /// The resolved `maxExtractLength`.
        write_limit: i32,
    },
    /// What froe does not reproduce, and why.
    Refused(String),
}

/// The definition's side of the extraction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageTika {
    mappings: BTreeMap<String, String>,
    custom_configuration: bool,
    write_limit: i32,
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

    /// What `newBinary` does with the property `property_name` of a node
    /// whose `jcr:mimeType` and `jcr:encoding` (strict single `STRING`s)
    /// are `mime` and `encoding`.
    #[must_use]
    pub fn plan(
        &self,
        mime: Option<&str>,
        encoding: Option<&str>,
        property_name: &str,
    ) -> PropertyPlan {
        let Some(mime) = mime else {
            return PropertyPlan::Nothing;
        };
        if self.custom_configuration {
            return PropertyPlan::Refused(
                "the definition carries its own Tika configuration (tika/config.xml)".to_owned(),
            );
        }
        let mapped = self.mappings.get(mime).map_or(mime, String::as_str);
        // `isSupportedMediaType`: `MediaType.parse`, compared with the
        // supported and the excluded types as `MediaType`s.
        let Some(parsed) = crate::tika_text::media_type::MediaType::parse(mapped) else {
            return PropertyPlan::Nothing;
        };
        let canonical = parsed.to_string();
        let excluded = NON_INDEXED.iter().any(|listed| {
            crate::tika_text::media_type::MediaType::parse(listed)
                .is_some_and(|listed| listed.to_string() == canonical)
        });
        if excluded || !SUPPORTED.iter().any(|(name, _)| *name == canonical) {
            return PropertyPlan::Nothing;
        }
        PropertyPlan::Parse {
            media_type: mapped.to_owned(),
            canonical,
            encoding: encoding
                .filter(|_| property_name == "jcr:data")
                .map(str::to_owned),
            write_limit: self.write_limit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ImageTika, PropertyPlan};

    fn image() -> ImageTika {
        ImageTika {
            mappings: std::collections::BTreeMap::new(),
            custom_configuration: false,
            write_limit: 100_000,
        }
    }

    fn parses(mime: &str) -> bool {
        matches!(
            image().plan(Some(mime), None, "jcr:data"),
            PropertyPlan::Parse { .. }
        )
    }

    #[test]
    fn only_supported_types_that_are_not_excluded_are_parsed() {
        assert!(parses("text/plain"));
        assert!(parses("application/pdf"));
        assert!(parses("Application/PDF"));
        assert!(parses("application/gzip"));
        assert!(parses("application/onenote; format=one"));
        assert!(!parses("text/html"));
        assert!(!parses("image/png"));
        assert!(!parses("IMAGE/PNG"));
        assert!(!parses("application/x-gzip"));
        assert!(!parses("video/mpeg"));
        assert!(!parses("application/pdf; charset=x"));
        assert!(!parses("not a type"));
        assert_eq!(image().plan(None, None, "jcr:data"), PropertyPlan::Nothing);
    }

    #[test]
    fn the_encoding_is_set_for_jcr_data_alone() {
        let PropertyPlan::Parse {
            encoding,
            canonical,
            ..
        } = image().plan(Some("Text/Plain"), Some("UTF-8"), "jcr:data")
        else {
            panic!("text/plain is parsed");
        };
        assert_eq!(encoding.as_deref(), Some("UTF-8"));
        assert_eq!(canonical, "text/plain");
        let PropertyPlan::Parse { encoding, .. } =
            image().plan(Some("text/plain"), Some("UTF-8"), "other")
        else {
            panic!("text/plain is parsed");
        };
        assert_eq!(encoding, None);
    }
}
