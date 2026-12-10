//! The text Oak 1.90.0 indexes for a `text/plain`, `text/csv` or
//! `text/tsv` binary in the pinned image, reproduced exactly —
//! `docs/analysis/tika-text.md`.
//!
//! `FulltextBinaryTextExtractor.newBinary` hands each value of the binary
//! property to Tika 1.28.5's `AutoDetectParser` with **one** `Metadata`
//! shared by all of the property's values, into a `WriteOutContentHandler`
//! bounded by the definition's write limit. For these three types the
//! parse is `TextAndCSVParser`'s:
//!
//! 1. `AutoDetectParser` sets `Content-Type` to the parsed type and throws
//!    `ZeroByteFileException` on an empty value; every non-empty value adds
//!    four `X-Parsed-By` values on its way down the parser chain.
//! 2. `AutoDetectReader` asks the image's encoding detectors: only
//!    `HtmlEncodingDetector` can answer (the universal and ICU detectors
//!    miss `juniversalchardet` and POI in the image), so the charset is the
//!    one an HTML `meta` names in the first 8 KiB (`html_encoding`) — or
//!    else the `charset` parameter of `Content-Type`, which only an earlier
//!    value of the same property can have set. With neither, the parse
//!    fails.
//! 3. The bytes are decoded by that charset's JDK decoder
//!    (`crate::java_charset`) through `InputStreamReader` and
//!    `BufferedReader`; a leading U+FEFF is dropped.
//! 4. `CSVSniffer` reads ahead (`csv_sniffer`); a table makes the parser
//!    reach for commons-csv, which the image lacks — the parse fails after
//!    `Content-Type` and `Content-Encoding` were updated.
//! 5. Otherwise the text is read in 4096-character chunks, each passed
//!    through `XHTMLContentHandler`'s invalid-character filter, inside an
//!    XHTML document whose only other text is its newlines: four, one per
//!    `meta` element (one per metadata value but `title`'s), and one after
//!    the paragraph.
//!
//! A failed parse is indexed as `TextExtractionError`; reaching the write
//! limit keeps the text written so far.

mod csv_sniffer;
pub(crate) mod html_encoding;
pub(crate) mod media_type;

#[cfg(test)]
mod tests;

use crate::java_charset::Charset;
pub use crate::java_charset::stream::Availability;
use crate::java_charset::stream::{BufferedReader, ByteStream, StreamDecoder};
use csv_sniffer::Sniffed;
use media_type::MediaType;

/// `FulltextBinaryTextExtractor.TEXT_EXTRACTION_ERROR`.
pub const TEXT_EXTRACTION_ERROR: &str = "TextExtractionError";

/// The write limit Oak uses when the definition sets none:
/// `-DEFAULT_MAX_EXTRACT_LENGTH × DEFAULT_MAX_FIELD_LENGTH`
/// (`-(-10) × 10 000`).
pub const DEFAULT_WRITE_LIMIT: i32 = 100_000;

/// `handleText`'s read size.
const CHUNK: usize = 4096;

/// `X-Parsed-By` values one parse adds: `CompositeParser`,
/// `DefaultParser` twice, `TextAndCSVParser`.
const PARSED_BY_PER_PARSE: usize = 4;

/// The declared type is not one Oak hands to `TextAndCSVParser`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotTextPath {
    /// The declared `jcr:mimeType`, as given.
    pub declared_mime_type: Option<String>,
}

impl std::fmt::Display for NotTextPath {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.declared_mime_type {
            Some(mime) => write!(
                out,
                "jcr:mimeType {mime:?} is not text/plain, text/csv or text/tsv, which Tika's \
                 TextAndCSVParser takes"
            ),
            None => out.write_str("no jcr:mimeType, so Oak extracts nothing"),
        }
    }
}

impl std::error::Error for NotTextPath {}

/// The text Oak indexes for one value: UTF-16 code units, as Java's
/// `String` holds them (a write limit can cut a surrogate pair).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedText {
    units: Vec<u16>,
}

impl ExtractedText {
    fn error() -> Self {
        Self {
            units: TEXT_EXTRACTION_ERROR.encode_utf16().collect(),
        }
    }

    /// The code units.
    #[must_use]
    pub fn units(&self) -> &[u16] {
        &self.units
    }

    /// Whether this is Oak's `TextExtractionError` marker.
    #[must_use]
    pub fn is_extraction_error(&self) -> bool {
        self.units
            .iter()
            .copied()
            .eq(TEXT_EXTRACTION_ERROR.encode_utf16())
    }

    /// The text as a Rust string, `None` if a write limit cut a surrogate
    /// pair.
    #[must_use]
    pub fn to_string_exact(&self) -> Option<String> {
        String::from_utf16(&self.units).ok()
    }

    /// The text with any unpaired surrogate replaced by U+FFFD.
    #[must_use]
    pub fn to_string_lossy(&self) -> String {
        String::from_utf16_lossy(&self.units)
    }
}

/// The extraction of one binary property: the `Metadata` its values share.
///
/// Create it for the property, then call [`TextExtractor::extract`] for
/// each value in order. Values Oak's `ExtractedTextCache` answers without
/// parsing must be skipped here, since they leave the metadata untouched.
#[derive(Clone, Debug)]
pub struct TextExtractor {
    /// `Content-Type`.
    content_type: String,
    /// Whether `Content-Encoding` holds a value.
    content_encoding: bool,
    /// How many `X-Parsed-By` values there are.
    parsed_by: usize,
    write_limit: i32,
}

impl TextExtractor {
    /// The extraction Oak starts for a property whose node declares
    /// `declared_mime_type` (`jcr:mimeType` after the definition's
    /// `tika/mimeTypes` mapping); `declared_encoding` is `jcr:encoding`
    /// when the property is `jcr:data` (Oak ignores it otherwise), and
    /// `write_limit` the definition's resolved `maxExtractLength`
    /// ([`DEFAULT_WRITE_LIMIT`] unless set; `-1` is unbounded).
    ///
    /// # Errors
    ///
    /// [`NotTextPath`] unless `MediaType.parse` of the type is exactly
    /// `text/plain`, `text/csv` or `text/tsv`: other types take other
    /// parsers, or none.
    pub fn new(
        declared_mime_type: Option<&str>,
        declared_encoding: Option<&str>,
        write_limit: i32,
    ) -> Result<Self, NotTextPath> {
        let not_text = || NotTextPath {
            declared_mime_type: declared_mime_type.map(str::to_owned),
        };
        let mime = declared_mime_type.ok_or_else(not_text)?;
        let parsed = MediaType::parse(mime).ok_or_else(not_text)?;
        if !["plain", "csv", "tsv"]
            .iter()
            .any(|subtype| parsed.is("text", subtype))
        {
            return Err(not_text());
        }
        Ok(Self {
            content_type: mime.to_owned(),
            content_encoding: declared_encoding.is_some(),
            parsed_by: 0,
            write_limit,
        })
    }

    /// Parse the property's next value, whose blob stream answers
    /// `available()` as `availability` says.
    ///
    /// # Panics
    ///
    /// Not in practice: the `Content-Type` it keeps is the declared type,
    /// which [`TextExtractor::new`] checked parses, or one it printed.
    pub fn extract(&mut self, bytes: &[u8], availability: Availability) -> ExtractedText {
        // `AutoDetectParser`: `TypeDetector` parses the `Content-Type` hint.
        let detected = MediaType::parse(&self.content_type)
            .expect("the text path only ever holds a parseable Content-Type");
        self.content_type = detected.to_string();
        if bytes.is_empty() {
            return ExtractedText::error();
        }
        self.parsed_by += PARSED_BY_PER_PARSE;
        let Some(charset) = html_encoding::detect(bytes).or_else(|| {
            detected
                .parameter("charset")
                .and_then(html_encoding::charset_for_name)
        }) else {
            return ExtractedText::error();
        };
        let mut reader = BufferedReader::new(StreamDecoder::new(
            ByteStream::new(bytes, availability),
            charset.new_decoder(),
        ));
        // `AutoDetectReader`: drop a leading U+FEFF.
        reader.mark(1);
        if reader.read() != Some(0xfeff) {
            reader.reset().expect("marked one character back");
        }
        let sniffed = csv_sniffer::best(&mut reader);
        self.content_encoding = true;
        match sniffed {
            Sniffed::Text => self.content_type = content_type("plain", charset, None),
            Sniffed::Delimited(delimiter) => {
                let (subtype, name) = if delimiter == u16::from(b'\t') {
                    ("tsv", "tab")
                } else {
                    ("csv", "comma")
                };
                // commons-csv is not in the image: `NoClassDefFoundError`.
                self.content_type = content_type(subtype, charset, Some(name));
                return ExtractedText::error();
            }
        }
        self.document(&mut reader)
    }

    /// `handleText`'s XHTML document, bounded by the write limit.
    fn document(&self, reader: &mut BufferedReader<'_>) -> ExtractedText {
        if self.write_limit < -1 {
            // `WriteOutContentHandler` writes a negative length:
            // `IndexOutOfBoundsException`, not the write limit.
            return ExtractedText::error();
        }
        let limit = usize::try_from(self.write_limit).ok();
        // `html`, `head`, a `meta` per metadata value, `title`, `/head`.
        let values = 1 + usize::from(self.content_encoding) + self.parsed_by;
        let mut units = vec![u16::from(b'\n'); 4 + values];
        let mut chunk = [0_u16; CHUNK];
        while let Some(count) = reader.read_into(&mut chunk, 0, CHUNK) {
            filter(&chunk[..count], &mut units);
            if limit.is_some_and(|limit| units.len() > limit) {
                break;
            }
        }
        units.push(u16::from(b'\n'));
        if let Some(limit) = limit {
            units.truncate(limit);
        }
        ExtractedText { units }
    }
}

/// What `TextAndCSVParser.parse` does with a stream inside the image's Tika
/// parse chain (`crate::tika`, which writes the XHTML document itself).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TextAndCsv {
    /// No detector and no `charset` parameter names a charset:
    /// `TikaException` before any metadata changes or output.
    NoCharset,
    /// `CSVSniffer` found a table: `Content-Type` and `Content-Encoding`
    /// are updated, then commons-csv, absent from the image, fails the
    /// parse with `NoClassDefFoundError`.
    Table {
        /// The `Content-Type` set.
        content_type: String,
        /// The `Content-Encoding` set.
        encoding: &'static str,
    },
    /// `handleText`: the metadata is updated, then the text forms one
    /// paragraph, written one `characters` call per `read(char[4096])`.
    Text {
        /// The `Content-Type` set.
        content_type: String,
        /// The `Content-Encoding` set.
        encoding: &'static str,
        /// What each `read` returned.
        reads: Vec<Vec<u16>>,
        /// Where the stream stood after each `read`: the bytes read, and
        /// whether a read had asked past the data.
        read_at: Vec<(usize, bool)>,
        /// Whether the read after the last threw (a zip entry's stream).
        threw: bool,
    },
    /// The stream threw before the text: in the BOM check or the sniffer.
    Threw,
}

/// `TextAndCSVParser.parse` of `bytes`, whose `Content-Type` is
/// `declared_type`, read through `stream` (over the same bytes): a blob's,
/// answering `available()` as it does, or a zip entry's.
///
/// `detect` sniffs for a table only when the type's base is `text/plain`,
/// `text/csv` or `text/tsv` (`SUPPORTED_TYPES`); any other type (one that
/// reaches the parser as a subtype of `text/plain`, `message/rfc822`) is
/// read as text in its own type with the charset added.
pub(crate) fn text_and_csv_over(
    stream: ByteStream<'_>,
    bytes: &[u8],
    declared_type: Option<&str>,
) -> TextAndCsv {
    let parsed = declared_type.and_then(MediaType::parse);
    let Some(charset) = detect_charset(bytes, parsed.as_ref()) else {
        return TextAndCsv::NoCharset;
    };
    let mut reader = BufferedReader::new(StreamDecoder::new(stream, charset.new_decoder()));
    reader.mark(1);
    let first = reader.read();
    if reader.input().threw() {
        return TextAndCsv::Threw;
    }
    if first != Some(0xfeff) {
        reader.reset().expect("marked one character back");
    }
    let sniffs = parsed.as_ref().is_none_or(|media_type| {
        ["plain", "csv", "tsv"]
            .iter()
            .any(|subtype| media_type.has_base("text", subtype))
    });
    let encoding = charset.name();
    let content_type = match (sniffs, parsed) {
        (false, Some(media_type)) => media_type.with_parameter("charset", encoding).to_string(),
        _ => match csv_sniffer::best(&mut reader) {
            _ if reader.input().threw() => return TextAndCsv::Threw,
            Sniffed::Text => content_type("plain", charset, None),
            Sniffed::Delimited(delimiter) => {
                let (subtype, name) = if delimiter == u16::from(b'\t') {
                    ("tsv", "tab")
                } else {
                    ("csv", "comma")
                };
                return TextAndCsv::Table {
                    content_type: content_type(subtype, charset, Some(name)),
                    encoding,
                };
            }
        },
    };
    let (mut reads, mut read_at) = (Vec::new(), Vec::new());
    let mut chunk = [0_u16; CHUNK];
    while let Some(count) = reader.read_into(&mut chunk, 0, CHUNK) {
        if reader.input().threw() {
            break;
        }
        reads.push(chunk[..count].to_vec());
        read_at.push((reader.input().position(), reader.input().past_end()));
    }
    TextAndCsv::Text {
        content_type,
        encoding,
        reads,
        read_at,
        threw: reader.input().threw(),
    }
}

/// `AutoDetectReader`'s charset: `HtmlEncodingDetector`'s, else the
/// `charset` parameter of `Content-Type`.
fn detect_charset(bytes: &[u8], content_type: Option<&MediaType>) -> Option<Charset> {
    html_encoding::detect(bytes).or_else(|| {
        content_type?
            .parameter("charset")
            .and_then(html_encoding::charset_for_name)
    })
}

/// Whether [`text_and_csv`] answers [`TextAndCsv::NoCharset`], which it
/// decides from the first 8 KiB and the type alone.
pub(crate) fn text_and_csv_finds_no_charset(bytes: &[u8], content_type: Option<&str>) -> bool {
    detect_charset(bytes, content_type.and_then(MediaType::parse).as_ref()).is_none()
}

/// `updateMetadata`'s `Content-Type`: `text/<subtype>` with the charset
/// and, for a table, the delimiter's name.
fn content_type(subtype: &str, charset: Charset, delimiter: Option<&str>) -> String {
    let mut media_type = MediaType::parse(&format!("text/{subtype}"))
        .expect("a simple type")
        .with_parameter("charset", charset.name());
    if let Some(delimiter) = delimiter {
        media_type = media_type.with_parameter("delimiter", delimiter);
    }
    media_type.to_string()
}

/// `XHTMLContentHandler.isInvalid`.
fn invalid(code_point: u32) -> bool {
    match code_point {
        0..0x20 => !matches!(code_point, 0x09 | 0x0a | 0x0d),
        0x7f..=0x9f | 0xd800..=0xdfff => true,
        0xe000..0x10000 => code_point > 0xfffd,
        _ => code_point > 0x10_ffff,
    }
}

/// `SafeContentHandler.filter` over one `characters` call: each invalid
/// code point, and each surrogate not paired within the chunk, becomes
/// U+FFFD.
fn filter(chunk: &[u16], out: &mut Vec<u16>) {
    let mut at = 0;
    while at < chunk.len() {
        let unit = chunk[at];
        let paired = (0xd800..0xdc00).contains(&unit)
            && chunk
                .get(at + 1)
                .is_some_and(|low| (0xdc00..0xe000).contains(low));
        let (code_point, width) = if paired {
            let low = chunk[at + 1];
            (
                0x10000 + ((u32::from(unit) - 0xd800) << 10) + (u32::from(low) - 0xdc00),
                2,
            )
        } else {
            (u32::from(unit), 1)
        };
        if invalid(code_point) {
            out.push(0xfffd);
        } else {
            out.extend_from_slice(&chunk[at..at + width]);
        }
        at += width;
    }
}

/// The text Oak indexes for a single-valued binary property, with the
/// default write limit and a stream that reports what remains
/// (`ByteArrayInputStream`, a segment value up to 16 512 bytes).
///
/// `resource_name` is accepted for the API's sake and ignored: Oak never
/// sets `Metadata.RESOURCE_NAME`, and the type detector Oak configures
/// would not read it.
///
/// # Errors
///
/// [`NotTextPath`] for a type Oak does not hand to `TextAndCSVParser`.
pub fn extract_text(
    bytes: &[u8],
    declared_mime_type: Option<&str>,
    declared_encoding: Option<&str>,
    resource_name: Option<&str>,
) -> Result<ExtractedText, NotTextPath> {
    let _ = resource_name;
    let mut extractor =
        TextExtractor::new(declared_mime_type, declared_encoding, DEFAULT_WRITE_LIMIT)?;
    Ok(extractor.extract(bytes, Availability::Remaining))
}
