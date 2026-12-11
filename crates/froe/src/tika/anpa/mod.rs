//! Tika 1.28.5's `iptc.IptcAnpaParser`: ANPA-1312 / IPTC 7901 news wire
//! messages (`text/vnd.iptc.anpa`).
//!
//! The parser cuts the stream into sections by control bytes — residue up
//! to `SOH`, the header up to `STX`, the body up to `ETX`, the footer up to
//! `EOT` — and pulls the heading, title, byline, source line and text out
//! of the body with hand-written scanners whose quirks decide the text Oak
//! indexes: the first two body bytes are lost when the body does not start
//! with `^`, the last byte of a body run is dropped, a header ending in
//! `0x13` or a footer of exactly two bytes throws, and so on. `section`
//! and `body` port them statement by statement.
//!
//! The wire format the parser assumes is an *instance field* that the
//! parser keeps from one parse to the next: a message naming none of
//! "ap-wf", "reuters", "new york times" and "bloomberg news" in its first
//! 512 KiB is parsed with the format of the last message that did. Where
//! the text depends on that history — the Reuters and Bloomberg body
//! scanners differ from the others — [`parse_anpa`] cannot know it and
//! refuses; [`parse_anpa_after`] takes the previous format.
//!
//! Each section reads `min(maxsize, available())` bytes: on a binary Oak
//! stores as a block list (16512 bytes or more, no data store) `available()`
//! is 0 and every section is empty; [`parse_anpa_from`] takes the stream.

mod body;
mod section;

use super::metadata::{Metadata, Property};
use super::oakstream::BlobStream;
use super::sink::{Document, Halt, Step};
use super::zip::DataEnd;
use super::{ExtractionError, Options};
use body::Fields;
use section::Sections;

/// The format `IptcAnpaParser` assumes for a message (its `FORMAT` field),
/// as far as the parse distinguishes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireFormat {
    /// `FMT_ANPA_1312`, the field's initial value.
    Anpa1312,
    /// `FMT_IPTC_AP`: the message names "ap-wf".
    AssociatedPress,
    /// `FMT_IPTC_RTR`: the message names "reuters".
    Reuters,
    /// `FMT_IPTC_NYT`: the message names "new york times".
    NewYorkTimes,
    /// `FMT_IPTC_BLM`: the message names "bloomberg news".
    Bloomberg,
}

impl WireFormat {
    /// `getFormatName()`.
    fn name(self) -> &'static str {
        match self {
            Self::Anpa1312 => "",
            Self::AssociatedPress => "Associated Press",
            Self::Reuters => "Reuters",
            Self::NewYorkTimes => "New York Times",
            Self::Bloomberg => "Bloomberg",
        }
    }
}

const CLASS: &str = "org.apache.tika.parser.iptc.IptcAnpaParser";

/// The text the image's Tika writes for `content` parsed as `media_type`
/// (`text/vnd.iptc.anpa`) by `IptcAnpaParser`, as [`super::parse`] does.
///
/// # Errors
///
/// As [`super::parse`]; [`ExtractionError::Undecidable`] when the message names no wire
/// service and its text depends on the format an earlier parse left in
/// the parser.
pub fn parse_anpa(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// [`parse_anpa`] for a parser whose previous message left `previous` as
/// its format (a fresh parser holds [`WireFormat::Anpa1312`]).
///
/// # Errors
///
/// As [`super::parse`].
pub fn parse_anpa_after(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
    previous: WireFormat,
) -> Result<super::JavaString, ExtractionError> {
    let stream = BlobStream::segment(content.len() as u64);
    parse_anpa_from(
        content,
        media_type,
        metadata,
        options,
        Some(previous),
        stream,
    )
}

/// [`parse_anpa`] with the previous format when known and the stream the
/// parser reads: [`parse_anpa`] assumes a segment-store binary
/// ([`BlobStream::segment`]), whose `available()` decides how much of the
/// message each section sees.
///
/// # Errors
///
/// As [`parse_anpa`].
pub fn parse_anpa_from(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
    previous: Option<WireFormat>,
    stream: BlobStream,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, |c, d, _| {
        parse_as(c, d, previous, stream)
    })
}

/// The format the parser holds after parsing `content`, `None` while
/// neither the message nor an earlier parse decided it.
#[must_use]
pub fn format_after(content: &[u8], previous: Option<WireFormat>) -> Option<WireFormat> {
    section::scan_format(content).or(previous)
}

/// The format the parser holds after parsing `content` when it held
/// `previous` before (`scanFormat`).
#[must_use]
pub fn wire_format(content: &[u8], previous: WireFormat) -> WireFormat {
    section::scan_format(content).unwrap_or(previous)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    parse_as(
        content,
        document,
        None,
        BlobStream::segment(content.len() as u64),
    )
}

/// `IptcAnpaParser.parse` with the inherited format, `None` when unknown.
pub(crate) fn parse_as(
    content: &[u8],
    document: &mut Document<'_>,
    previous: Option<WireFormat>,
    stream: BlobStream,
) -> Step {
    parse_source(content, document, previous, Source::Blob(stream))
}

/// The leaf parser's `parse` over a zip entry's `TikaInputStream` (see
/// [`crate::tika::zip::BufferedEntry`]): the entry's data, where its
/// inflater ran out of input (`fills`), and how its data ends. Its
/// `available()` bounds each section, and a read past a throwing end
/// leaves that section empty, as `getSection` catches the `IOException`.
pub(crate) fn parse_entry(
    content: &[u8],
    document: &mut Document<'_>,
    fills: &[u64],
    end: DataEnd,
) -> Step {
    parse_source(content, document, None, Source::Entry(fills, end))
}

/// The stream the parser reads.
#[derive(Clone, Copy)]
enum Source<'a> {
    /// A blob's or a byte array's.
    Blob(BlobStream),
    /// A zip entry's, with its inflater's fills and how its data ends.
    Entry(&'a [u64], DataEnd),
}

/// [`parse_as`] over `source`.
fn parse_source(
    content: &[u8],
    document: &mut Document<'_>,
    previous: Option<WireFormat>,
    stream: Source<'_>,
) -> Step {
    document.bytes_read = content.len() as u64;
    let format = match (section::scan_format(content), previous) {
        (Some(format), _) | (None, Some(format)) => format,
        (None, None) => {
            // The body scanners tell only Reuters and Bloomberg apart.
            let outcomes = [
                WireFormat::Anpa1312,
                WireFormat::Reuters,
                WireFormat::Bloomberg,
            ]
            .map(|format| load(content, format, stream).map(|fields| fields.text_parts()));
            if outcomes.iter().any(|outcome| *outcome != outcomes[0]) {
                return Err(Halt::undecidable(
                    super::Undecidable::JvmHistory,
                    "an ANPA message naming no wire service, whose text depends on the format \
                     an earlier parse left in IptcAnpaParser",
                ));
            }
            WireFormat::Anpa1312
        }
    };
    let fields = load(content, format, stream)?;
    set_metadata(document.metadata, &fields, format);
    document.start("p")?;
    document.characters(&latin1(&clean(&fields.body)))?;
    document.end("p")?;
    document.end_document()
}

/// `loadProperties`: the sections, parsed.
fn load(content: &[u8], format: WireFormat, source: Source<'_>) -> Step<Fields> {
    let mut blob;
    let mut entry;
    let stream: &mut dyn Sections = match source {
        Source::Blob(model) => {
            blob = section::Stream::new(content, model);
            &mut blob
        }
        Source::Entry(fills, end) => {
            entry = section::EntryStream::new(content, fills, end);
            &mut entry
        }
    };
    let _residual = stream.section(section::RESIDUAL)?;
    let header = stream.section(section::HEADER)?;
    section::parse_header(&header)?;
    let body = stream.section(section::BODY)?;
    let mut fields = body::parse_body(body, format)?;
    let footer = stream.section(section::FOOTER)?;
    let (_publisher, datetime) = section::parse_footer(&footer)?;
    fields.datetime = datetime;
    Ok(fields)
}

const KEYWORDS: Property = Property::composite(
    Property::bag("dc:subject"),
    &[
        Property::bag("meta:keyword"),
        Property::bag("Keywords"),
        Property::bag("subject"),
    ],
);
const CREATOR: Property = Property::composite(
    Property::bag("dc:creator"),
    &[
        Property::bag("meta:author"),
        Property::bag("creator"),
        Property::bag("Author"),
    ],
);
const CREATED: Property = Property::composite(
    Property::text("dcterms:created"),
    &[
        Property::text("meta:creation-date"),
        Property::text("Creation-Date"),
    ],
);
const MODIFIED: Property = Property::composite(
    Property::text("dcterms:modified"),
    &[
        Property::text("date"),
        Property::text("meta:save-date"),
        Property::text("Last-Save-Date"),
        Property::text("modified"),
        Property::text("Last-Modified"),
    ],
);
const SOURCE: Property =
    Property::composite(Property::text("dc:source"), &[Property::text("source")]);
const PUBLISHER: Property = Property::composite(
    Property::text("dc:publisher"),
    &[Property::text("publisher")],
);

/// `setMetadata`. Every value is set, so each name holds exactly one.
///
/// The created and modified dates are the footer's date-time as
/// `SimpleDateFormat` re-formats it — or the time of the parse when it
/// does not parse —, which froe does not reproduce: they hold the raw
/// footer text instead. No text depends on them.
fn set_metadata(metadata: &mut Metadata, fields: &Fields, format: WireFormat) {
    let text = |bytes: &[u8]| String::from_utf16_lossy(&latin1(&clean(bytes)));
    metadata.set_name("Content-Type", "text/anpa-1312");
    metadata.set(&super::metadata::TITLE, &text(&fields.title));
    metadata.set(&KEYWORDS, &text(&fields.heading));
    metadata.set(&CREATOR, &text(&fields.author));
    metadata.set(&CREATED, &text(&fields.datetime));
    metadata.set(&MODIFIED, &text(&fields.datetime));
    metadata.set(&SOURCE, &text(&fields.source));
    metadata.set(&PUBLISHER, format.name());
}

/// `clean`: the doubled quotes and the Windows quotes become ASCII quotes,
/// then `String.trim`. The strings are bytes as `(char) (b & 0xff)`.
fn clean(value: &[u8]) -> Vec<u8> {
    let value = replace(value, b"``", b"`");
    let value = replace(&value, b"''", b"'");
    let value: Vec<u8> = value
        .iter()
        .map(|&byte| match byte {
            0x91 | 0x92 => b'\'',
            0x93 | 0x94 => b'"',
            other => other,
        })
        .collect();
    java_trim(&value).to_vec()
}

/// `String.replaceAll` with a literal pattern: left to right, without
/// overlap.
fn replace(value: &[u8], pattern: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        if value[index..].starts_with(pattern) {
            out.extend_from_slice(with);
            index += pattern.len();
        } else {
            out.push(value[index]);
            index += 1;
        }
    }
    out
}

/// `String.trim`: drops code units up to U+0020 at both ends.
pub(crate) fn java_trim(value: &[u8]) -> &[u8] {
    let start = value
        .iter()
        .position(|&byte| byte > b' ')
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|&byte| byte > b' ')
        .map_or(start, |end| end + 1);
    &value[start..end.max(start)]
}

/// Bytes as the `char`s `(char) (b & 0xff)` makes of them.
fn latin1(bytes: &[u8]) -> Vec<u16> {
    bytes.iter().map(|&byte| u16::from(byte)).collect()
}
