//! The parser each media type reaches in the image, and which of them froe
//! reproduces.
//!
//! [`TYPES`] is `AutoDetectParser.getSupportedTypes` as the running image
//! answers it — Oak's `AutoDetectParser`, built through `oak-search`'s
//! `OSGi` wiring over Oak's `tika-config.xml` — with the leaf parser each
//! type reaches (the `content_edit` interop phase's probe records the same
//! table). Leaf class names drop `org.apache.tika.parser.`.
//! `docs/analysis/tika-parsers.md` says, per parser, whether it produces
//! text in the image and what froe reproduces.

mod entry;
mod text_and_csv;

pub(crate) use entry::{EntryStream, parse_embedded_entry};

use super::oakstream::BlobStream;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Metadata, Options, Undecidable, detect, mime};
use super::{
    afm, anpa, applefile, audio, chm, class, dbf, dcxml, dif, fictionbook, flatodf, flv, idml,
    isatab, jbig2, mbox, midi, mif, mp3, msowner, odf, onenote, pdf, rtf, spreadsheetml, ttf,
    wordml, wordperfect, xliff, xlz,
};

/// A leaf parser, as froe runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafParser {
    /// `EmptyParser`, which the configuration hands its listed types.
    Empty,
    /// `rtf.RTFParser`.
    Rtf,
    /// `pdf.PDFParser`.
    Pdf,
    /// `odf.OpenDocumentParser`.
    OpenDocument,
    /// `odf.FlatOpenDocumentParser`.
    FlatOpenDocument,
    /// `indesign.IDMLParser`.
    Idml,
    /// `xliff.XLZParser`.
    Xlz,
    /// `xml.DcXMLParser`.
    DcXml,
    /// `xml.FictionBookParser`.
    FictionBook,
    /// `dif.DIFParser`.
    Dif,
    /// `microsoft.xml.WordMLParser`.
    WordMl,
    /// `microsoft.xml.SpreadsheetMLParser`.
    SpreadsheetMl,
    /// `xliff.XLIFF12Parser`.
    Xliff,
    /// `audio.AudioParser`.
    Audio,
    /// `audio.MidiParser`.
    Midi,
    /// `mp3.Mp3Parser`.
    Mp3,
    /// `video.FLVParser`.
    Flv,
    /// `image.ImageParser`, which only `image/x-jbig2` reaches.
    Jbig2,
    /// `font.AdobeFontMetricParser`.
    AdobeFontMetric,
    /// `font.TrueTypeParser`.
    TrueType,
    /// `asm.ClassParser`.
    JavaClass,
    /// `microsoft.MSOwnerFileParser`.
    OwnerFile,
    /// `iptc.IptcAnpaParser`.
    IptcAnpa,
    /// `dbf.DBFParser`.
    Dbf,
    /// `apple.AppleSingleFileParser`.
    AppleSingle,
    /// `mbox.MboxParser`.
    Mbox,
    /// `wordperfect.WordPerfectParser`.
    WordPerfect,
    /// `chm.ChmParser`.
    Chm,
    /// `mif.MIFParser`.
    Mif,
    /// `isatab.ISArchiveParser`.
    IsaTab,
    /// `microsoft.onenote.OneNoteParser`.
    OneNote,
    /// A parser that returns before it writes anything because what it
    /// needs is absent from the image: `gdal.GDALParser` (no `gdalinfo`
    /// on the path) and `geo.topic.GeoParser` (no gazetteer or name-finder
    /// model). Its class name.
    Absent(&'static str),
    /// A parser whose first step links against a library the image does
    /// not ship (POI, Bouncy Castle, `NetCDF`, metadata-extractor), so every
    /// parse throws `NoClassDefFoundError` before it writes a character:
    /// its class name and the class it cannot load.
    Unlinked(&'static str, &'static str),
    /// `csv.TextAndCSVParser`.
    TextAndCsv,
}

impl LeafParser {
    /// The parser's fully qualified class name.
    #[must_use]
    pub fn class_name(self) -> &'static str {
        match self {
            Self::Empty => "org.apache.tika.parser.EmptyParser",
            Self::Rtf => "org.apache.tika.parser.rtf.RTFParser",
            Self::Pdf => "org.apache.tika.parser.pdf.PDFParser",
            Self::OpenDocument => "org.apache.tika.parser.odf.OpenDocumentParser",
            Self::FlatOpenDocument => "org.apache.tika.parser.odf.FlatOpenDocumentParser",
            Self::Idml => "org.apache.tika.parser.indesign.IDMLParser",
            Self::Xlz => "org.apache.tika.parser.xliff.XLZParser",
            Self::DcXml => "org.apache.tika.parser.xml.DcXMLParser",
            Self::FictionBook => "org.apache.tika.parser.xml.FictionBookParser",
            Self::Dif => "org.apache.tika.parser.dif.DIFParser",
            Self::WordMl => "org.apache.tika.parser.microsoft.xml.WordMLParser",
            Self::SpreadsheetMl => "org.apache.tika.parser.microsoft.xml.SpreadsheetMLParser",
            Self::Xliff => "org.apache.tika.parser.xliff.XLIFF12Parser",
            Self::Audio => "org.apache.tika.parser.audio.AudioParser",
            Self::Midi => "org.apache.tika.parser.audio.MidiParser",
            Self::Mp3 => "org.apache.tika.parser.mp3.Mp3Parser",
            Self::Flv => "org.apache.tika.parser.video.FLVParser",
            Self::Jbig2 => "org.apache.tika.parser.image.ImageParser",
            Self::AdobeFontMetric => "org.apache.tika.parser.font.AdobeFontMetricParser",
            Self::TrueType => "org.apache.tika.parser.font.TrueTypeParser",
            Self::JavaClass => "org.apache.tika.parser.asm.ClassParser",
            Self::OwnerFile => "org.apache.tika.parser.microsoft.MSOwnerFileParser",
            Self::IptcAnpa => "org.apache.tika.parser.iptc.IptcAnpaParser",
            Self::Dbf => "org.apache.tika.parser.dbf.DBFParser",
            Self::AppleSingle => "org.apache.tika.parser.apple.AppleSingleFileParser",
            Self::Mbox => "org.apache.tika.parser.mbox.MboxParser",
            Self::WordPerfect => "org.apache.tika.parser.wordperfect.WordPerfectParser",
            Self::Chm => "org.apache.tika.parser.chm.ChmParser",
            Self::Mif => "org.apache.tika.parser.mif.MIFParser",
            Self::IsaTab => "org.apache.tika.parser.isatab.ISArchiveParser",
            Self::OneNote => "org.apache.tika.parser.microsoft.onenote.OneNoteParser",
            Self::TextAndCsv => TEXT_AND_CSV,
            Self::Absent(name) | Self::Unlinked(name, _) => name,
        }
    }
}

/// The leaf parser the image's Tika picks for `media_type` (its
/// `MediaType.toString` form), if it parses that type at all.
#[must_use]
pub fn leaf_parser(media_type: &str) -> Option<LeafParser> {
    let index = TYPES
        .binary_search_by(|(name, _)| name.cmp(&media_type))
        .ok()?;
    Some(match TYPES[index].1 {
        "EmptyParser" => LeafParser::Empty,
        "rtf.RTFParser" => LeafParser::Rtf,
        "pdf.PDFParser" => LeafParser::Pdf,
        "gdal.GDALParser" | "geo.topic.GeoParser" => LeafParser::Absent(CLASSES[index]),
        "csv.TextAndCSVParser" => LeafParser::TextAndCsv,
        short => match (ported(short), unlinked_class(short)) {
            (Some(parser), _) => parser,
            (None, Some(missing)) => LeafParser::Unlinked(CLASSES[index], missing),
            // `TYPES` is a constant table and every row names one of the
            // parsers above (`every_listed_type_is_dispatched`): no media
            // type reaches this arm.
            (None, None) => unreachable!("{short} is a parser TYPES does not list"),
        },
    })
}

/// The leaf parsers froe ports as their own modules, by short class name.
fn ported(short_name: &str) -> Option<LeafParser> {
    Some(match short_name {
        "odf.OpenDocumentParser" => LeafParser::OpenDocument,
        "odf.FlatOpenDocumentParser" => LeafParser::FlatOpenDocument,
        "indesign.IDMLParser" => LeafParser::Idml,
        "xliff.XLZParser" => LeafParser::Xlz,
        "xml.DcXMLParser" => LeafParser::DcXml,
        "xml.FictionBookParser" => LeafParser::FictionBook,
        "dif.DIFParser" => LeafParser::Dif,
        "microsoft.xml.WordMLParser" => LeafParser::WordMl,
        "microsoft.xml.SpreadsheetMLParser" => LeafParser::SpreadsheetMl,
        "xliff.XLIFF12Parser" => LeafParser::Xliff,
        "audio.AudioParser" => LeafParser::Audio,
        "audio.MidiParser" => LeafParser::Midi,
        "mp3.Mp3Parser" => LeafParser::Mp3,
        "video.FLVParser" => LeafParser::Flv,
        "image.ImageParser" => LeafParser::Jbig2,
        "font.AdobeFontMetricParser" => LeafParser::AdobeFontMetric,
        "font.TrueTypeParser" => LeafParser::TrueType,
        "asm.ClassParser" => LeafParser::JavaClass,
        "microsoft.MSOwnerFileParser" => LeafParser::OwnerFile,
        "iptc.IptcAnpaParser" => LeafParser::IptcAnpa,
        "dbf.DBFParser" => LeafParser::Dbf,
        "apple.AppleSingleFileParser" => LeafParser::AppleSingle,
        "mbox.MboxParser" => LeafParser::Mbox,
        "wordperfect.WordPerfectParser" => LeafParser::WordPerfect,
        "chm.ChmParser" => LeafParser::Chm,
        "mif.MIFParser" => LeafParser::Mif,
        "isatab.ISArchiveParser" => LeafParser::IsaTab,
        "microsoft.onenote.OneNoteParser" => LeafParser::OneNote,
        _ => return None,
    })
}

/// The class a parser's `parse` needs first and the image lacks, for the
/// parsers that fail that way on every input (each confirmed in the image
/// with the probe vectors, and by reading `parse` up to that class).
fn unlinked_class(short_name: &str) -> Option<&'static str> {
    Some(match short_name {
        "crypto.TSDParser" => "org.bouncycastle.tsp.cms.CMSTimeStampedData",
        "microsoft.OldExcelParser" => "org.apache.poi.hssf.extractor.OldExcelExtractor",
        "microsoft.TNEFParser" => "org.apache.poi.hmef.HMEFMessage",
        "microsoft.ooxml.xwpf.ml2006.Word2006MLParser" => {
            "org.apache.poi.xwpf.usermodel.XWPFRelation"
        }
        "executable.ExecutableParser" | "image.BPGParser" | "image.ICNSParser" => {
            "org.apache.poi.util.IOUtils"
        }
        "wordperfect.QuattroProParser" => "org.apache.poi.poifs.filesystem.DocumentInputStream",
        "grib.GribParser" => "ucar.nc2.dataset.NetcdfDataset",
        "hdf.HDFParser" | "netcdf.NetCDFParser" => "ucar.nc2.NetcdfFile",
        "image.HeifParser" | "image.WebPParser" => "com.drew.metadata.MetadataException",
        _ => return None,
    })
}

/// Runs `parser` over `content`.
pub(crate) fn run(
    parser: LeafParser,
    content: &[u8],
    document: &mut Document<'_>,
    options: Options<'_>,
) -> Step {
    match parser {
        // `EmptyParser.parse`: an XHTML document with nothing in its body.
        LeafParser::Empty => document.end_document(),
        LeafParser::Rtf => rtf::parse(content, document, options),
        LeafParser::Pdf => pdf::extract::parse(content, document, options),
        LeafParser::OpenDocument => odf::parse(content, document, options),
        LeafParser::FlatOpenDocument => flatodf::parse(content, document, options),
        LeafParser::Idml => idml::parse(content, document, options),
        LeafParser::Xlz => xlz::parse(content, document, options),
        LeafParser::DcXml => dcxml::parse(content, document, options),
        LeafParser::FictionBook => fictionbook::parse(content, document, options),
        LeafParser::Dif => dif::parse(content, document, options),
        LeafParser::WordMl => wordml::parse(content, document, options),
        LeafParser::SpreadsheetMl => spreadsheetml::parse(content, document, options),
        LeafParser::Xliff => xliff::parse(content, document, options),
        LeafParser::Audio => audio::parse(content, document, options),
        LeafParser::Midi => midi::parse(content, document, options),
        LeafParser::Mp3 => mp3::parse(content, document, options),
        LeafParser::Flv => flv::parse(content, document, options),
        LeafParser::Jbig2 => jbig2::parse(content, document, options),
        LeafParser::AdobeFontMetric => afm::parse(content, document, options),
        LeafParser::TrueType => ttf::parse(content, document, options),
        LeafParser::JavaClass => class::parse(content, document, options),
        LeafParser::OwnerFile => msowner::parse(content, document, options),
        LeafParser::IptcAnpa => anpa::parse(content, document, options),
        LeafParser::Dbf => dbf::parse(content, document, options),
        LeafParser::AppleSingle => applefile::parse(content, document, options),
        LeafParser::Mbox => mbox::parse(content, document, options),
        LeafParser::WordPerfect => wordperfect::parse(content, document, options),
        LeafParser::Chm => chm::parse(content, document, options),
        LeafParser::Mif => mif::parse(content, document, options),
        LeafParser::IsaTab => isatab::parse(content, document, options),
        LeafParser::OneNote => onenote::parse(content, document, options),
        // `GDALParser.parse` returns when `ExternalParser.check("gdalinfo")`
        // fails, `GeoParser.parse` when `isAvailable` finds no model: the
        // handler sees no event at all, so not even the XHTML head.
        LeafParser::Absent(_) => Ok(()),
        // Oak catches every `Throwable`, `LinkageError` included.
        LeafParser::Unlinked(_, missing) => Err(Halt::failed(format!(
            "java.lang.NoClassDefFoundError: {}",
            missing.replace('.', "/")
        ))),
        LeafParser::TextAndCsv => {
            text_and_csv::parse(content, document, BlobStream::segment(content.len() as u64))
        }
    }
}

/// `TextAndCSVParser.parse` of `content` read from a stream that answers
/// `available()` as `stream` does — [`run`] assumes a segment binary's.
pub(crate) fn parse_text_and_csv(
    content: &[u8],
    document: &mut Document<'_>,
    stream: BlobStream,
) -> Step {
    text_and_csv::parse(content, document, stream)
}

/// `csv.TextAndCSVParser`'s class name.
pub(crate) const TEXT_AND_CSV: &str = "org.apache.tika.parser.csv.TextAndCSVParser";

/// `CompositeParser.getParser`: the leaf parser of `media_type` (as the
/// registry normalizes it) or of its nearest supertype
/// (`MediaTypeRegistry.getSupertype`) that has one, else the fallback
/// `EmptyParser`.
pub(crate) fn composite_leaf_parser(media_type: &str) -> LeafParser {
    mime::composite_lookup(media_type, leaf_parser).unwrap_or(LeafParser::Empty)
}

/// Oak's `AutoDetectParser` choosing the parser of `media_type`, with the
/// `X-Parsed-By` values each `CompositeParser.parse` level records: the
/// configuration's composite, then — for every parser but the
/// configuration's own `EmptyParser` — Oak's `DefaultParser`, which under
/// `OSGi` holds the `DefaultParser` tika-parsers' bundle activator
/// registers as a service, and finally the leaf. A type no configured
/// parser supports (nor any supertype) reaches the `AutoDetectParser`'s
/// own fallback `EmptyParser` directly, which records only itself (as
/// the pinned image shows for `application/x-unknown`).
pub(crate) fn choose_parser(metadata: &mut Metadata, media_type: &str) -> LeafParser {
    let Some(parser) = mime::composite_lookup(media_type, leaf_parser) else {
        metadata.add_name("X-Parsed-By", LeafParser::Empty.class_name());
        return LeafParser::Empty;
    };
    metadata.add_name("X-Parsed-By", "org.apache.tika.parser.CompositeParser");
    if parser != LeafParser::Empty {
        metadata.add_name("X-Parsed-By", "org.apache.tika.parser.DefaultParser");
        metadata.add_name("X-Parsed-By", "org.apache.tika.parser.DefaultParser");
    }
    metadata.add_name("X-Parsed-By", parser.class_name());
    parser
}

/// Whether a failure's reason names a Java `Error` (`NoClassDefFoundError`
/// and the like), which no Tika class catches, rather than an exception:
/// its first word, up to a colon, is a class name ending in `Error` — not
/// `Error` alone, which begins messages such as `PDFBox`'s.
pub(crate) fn is_java_error(reason: &str) -> bool {
    let thrown = reason.split(':').next().unwrap_or_default();
    let simple = thrown.rsplit('.').next().unwrap_or_default();
    !thrown.contains(' ') && simple.len() > "Error".len() && simple.ends_with("Error")
}

/// Whether `TextAndCSVParser.parse` of `content` with `metadata` throws
/// before it reads past its encoding detectors' prefix: neither
/// `HtmlEncodingDetector` nor the `charset` parameter of `Content-Type`
/// names a charset.
pub(crate) fn text_and_csv_finds_no_charset(content: &[u8], metadata: &Metadata) -> bool {
    text_and_csv::finds_no_charset(content, metadata.get("Content-Type"))
}

/// `ParsingEmbeddedDocumentExtractor.parseEmbedded(stream,
/// EmbeddedContentHandler(document's handler), metadata, false)` with Oak's
/// context, where the document's handler is its `XHTMLContentHandler`: the
/// embedded document is parsed by Oak's `AutoDetectParser` (`TypeDetector`,
/// so by `metadata`'s `Content-Type`, octet-stream without one) into
/// `EmbeddedContentHandler(BodyContentHandler(..))`.
///
/// The embedded parse runs with its own handler chain and no write limit
/// ([`Document::recording_for`]); its body events then reach `document`'s
/// chain ([`Document::replay`]), where the container's write limit and
/// `SecureContentHandler` apply and propagate. The embedded parse's own
/// failure — a `TikaException`, which is also what `CompositeParser` makes
/// of an `IOException` or `RuntimeException`, an empty stream's
/// `ZeroByteFileException`, an `EncryptedDocumentException` or its own
/// `SecureContentHandler`'s — is swallowed, a Java `Error` propagates, and
/// a refused parse (one whose outcome froe cannot know) stays refused.
pub(crate) fn parse_embedded_body(
    document: &mut Document<'_>,
    content: &[u8],
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Step {
    embedded_body(document, content, metadata, options, false)
}

/// [`parse_embedded_body`] where the document's handler is the one below
/// its `XHTMLContentHandler` (`FictionBookParser`'s): the body events reach
/// it unformatted and unfiltered ([`Document::replay_raw`]).
pub(crate) fn parse_embedded_raw_body(
    document: &mut Document<'_>,
    content: &[u8],
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Step {
    embedded_body(document, content, metadata, options, true)
}

/// Maximum recursive embedded-document dispatch depth.
pub(super) const MAX_EMBEDDED_DEPTH: usize = 64;

/// [`parse_embedded_body`], replaying raw when `raw`.
fn embedded_body(
    document: &mut Document<'_>,
    content: &[u8],
    metadata: &mut Metadata,
    options: Options<'_>,
    raw: bool,
) -> Step {
    if document.embedded_depth >= MAX_EMBEDDED_DEPTH {
        return Err(Halt::undecidable(
            Undecidable::StackDepth,
            "embedded document nesting exceeds parser stack depth limit",
        ));
    }
    let media_type = metadata
        .get("Content-Type")
        .unwrap_or(detect::OCTET_STREAM)
        .to_owned();
    metadata.set_name("Content-Type", &media_type);
    if content.is_empty() {
        return Ok(());
    }
    let parser = choose_parser(metadata, &media_type);
    let outcome = {
        let mut embedded = Document::recording_for(metadata, document);
        embedded.embedded_depth = document.embedded_depth + 1;
        let embedded_options = Options {
            write_limit: None,
            ..options
        };
        let outcome = entry::run_over_bytes(parser, content, &mut embedded, embedded_options);
        let events = embedded.take_body_events();
        if raw {
            document.replay_raw(&events)?;
        } else {
            document.replay(&events)?;
        }
        outcome
    };
    match outcome {
        Err(Halt::Error(ExtractionError::Failed { reason })) if is_java_error(&reason) => {
            Err(Halt::failed(reason))
        }
        Err(halt) if halt.is_refusal() => Err(halt),
        _ => Ok(()),
    }
}

/// Every type the image's `AutoDetectParser` supports, sorted, with its
/// leaf parser.
pub const TYPES: &[(&str, &str)] = &[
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

/// [`TYPES`]' leaf parsers by fully qualified class name, in the same
/// order.
const CLASSES: &[&str] = &[
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.apple.AppleSingleFileParser",
    "org.apache.tika.parser.chm.ChmParser",
    "org.apache.tika.parser.dif.DIFParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.geo.topic.GeoParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.asm.ClassParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.mbox.MboxParser",
    "org.apache.tika.parser.microsoft.onenote.OneNoteParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.pdf.PDFParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.rtf.RTFParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.crypto.TSDParser",
    "org.apache.tika.parser.indesign.IDMLParser",
    "org.apache.tika.parser.mif.MIFParser",
    "org.apache.tika.parser.microsoft.OldExcelParser",
    "org.apache.tika.parser.microsoft.OldExcelParser",
    "org.apache.tika.parser.microsoft.OldExcelParser",
    "org.apache.tika.parser.microsoft.OldExcelParser",
    "org.apache.tika.parser.microsoft.OldExcelParser",
    "org.apache.tika.parser.chm.ChmParser",
    "org.apache.tika.parser.microsoft.xml.SpreadsheetMLParser",
    "org.apache.tika.parser.microsoft.TNEFParser",
    "org.apache.tika.parser.microsoft.ooxml.xwpf.ml2006.Word2006MLParser",
    "org.apache.tika.parser.microsoft.xml.WordMLParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.FlatOpenDocumentParser",
    "org.apache.tika.parser.odf.FlatOpenDocumentParser",
    "org.apache.tika.parser.odf.FlatOpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.odf.FlatOpenDocumentParser",
    "org.apache.tika.parser.odf.OpenDocumentParser",
    "org.apache.tika.parser.wordperfect.WordPerfectParser",
    "org.apache.tika.parser.wordperfect.WordPerfectParser",
    "org.apache.tika.parser.wordperfect.WordPerfectParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.chm.ChmParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.executable.ExecutableParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.dbf.DBFParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.executable.ExecutableParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.executable.ExecutableParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.xml.FictionBookParser",
    "org.apache.tika.parser.font.AdobeFontMetricParser",
    "org.apache.tika.parser.font.TrueTypeParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.grib.GribParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.hdf.HDFParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.isatab.ISArchiveParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.mif.MIFParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.audio.MidiParser",
    "org.apache.tika.parser.microsoft.MSOwnerFileParser",
    "org.apache.tika.parser.executable.ExecutableParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.netcdf.NetCDFParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.executable.ExecutableParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.wordperfect.QuattroProParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.executable.ExecutableParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.microsoft.TNEFParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.xliff.XLIFF12Parser",
    "org.apache.tika.parser.xliff.XLZParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.xml.DcXMLParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.audio.AudioParser",
    "org.apache.tika.parser.audio.MidiParser",
    "org.apache.tika.parser.mp3.Mp3Parser",
    "org.apache.tika.parser.audio.AudioParser",
    "org.apache.tika.parser.audio.AudioParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.image.BPGParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.image.HeifParser",
    "org.apache.tika.parser.image.HeifParser",
    "org.apache.tika.parser.image.HeifParser",
    "org.apache.tika.parser.image.HeifParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.image.ICNSParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.xml.DcXMLParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.image.WebPParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.image.BPGParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.image.ImageParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.gdal.GDALParser",
    "org.apache.tika.parser.EmptyParser",
    "org.apache.tika.parser.csv.TextAndCSVParser",
    "org.apache.tika.parser.csv.TextAndCSVParser",
    "org.apache.tika.parser.csv.TextAndCSVParser",
    "org.apache.tika.parser.iptc.IptcAnpaParser",
    "org.apache.tika.parser.video.FLVParser",
];

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
