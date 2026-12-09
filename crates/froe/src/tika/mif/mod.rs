//! Tika 1.28.5's `MIFParser` (`org.apache.tika.parser.mif`): Adobe
//! `FrameMaker` Interchange Format.
//!
//! `MIFParser.parse` opens an `AutoDetectReader` before anything else. The
//! image's only answering detector is `HtmlEncodingDetector`
//! (`tika::htmlcharset`): a file without a usable `<meta charset>` in
//! its first 8192 bytes (and no `charset` parameter on its type) throws
//! `TikaException("Failed to detect the character encoding of a
//! document")`, with no text. Otherwise the input is read in that charset
//! (the JDK's `REPLACE` decoding, through [`super::JavaCharsets`]) by a
//! `BufferedReader`; a leading U+FEFF is skipped once.
//!
//! The first line must then be `<MIFFile ` and ASCII digits up to its
//! first `>` (`versionPattern.matches`): `<MIFFile 8.00>` fails that
//! (`.` is not a digit), as does any version below 8 or none at all. The
//! reader is reset to the mark `AutoDetectReader` set at the start, so
//! the extractor sees the U+FEFF again; the mark (read-ahead limit 1)
//! survives only when the first line ended inside the reader's first
//! buffer fill, else `reset` throws. `Content-Encoding` becomes the
//! charset, and `MIFExtractor` turns the lines into SAX events for
//! `MIFContentHandler` (the `extractor` module).

mod extractor;

use super::metadata::Metadata;
use super::oakstream::BlobStream;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options, htmlcharset};

/// `MIFParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.mif.MIFParser";

/// `BufferedReader`'s default buffer: the most chars its first fill reads.
const READER_BUFFER: usize = 8192;

/// `StreamDecoder.DEFAULT_BYTE_BUFFER_SIZE`: the bytes it asks for at once.
const DECODER_BYTES: usize = 8192;

/// What `SUPPORTED_TYPES.stream().findFirst()` gives in the image: the
/// first of the parser's `HashSet`.
const FIRST_SUPPORTED_TYPE: &str = "application/x-mif";

/// The text the image's Tika writes for a MIF document parsed as
/// `media_type` (`application/vnd.mif` or `application/x-maker`), with
/// `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (no charset
/// found, a version line other than `<MIFFile ` and digits ≥ 8, a lost
/// reader mark, element nesting past `SecureContentHandler`'s limit);
/// [`ExtractionError::Unsupported`] when the charset found is one
/// [`super::JavaCharsets`] cannot decode, or when the type carries a
/// `charset` parameter.
///
/// The binary is read as the segment store without a data store hands it
/// over ([`BlobStream::segment`]); [`parse_mif_from`] takes another stream.
pub fn parse_mif(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// [`parse_mif`] over the blob stream `stream`, whose `available()`
/// decides how many chars `BufferedReader`'s first fill decodes, and so
/// whether its mark survives a long first line.
///
/// # Errors
///
/// As [`parse_mif`].
pub fn parse_mif_from(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
    stream: BlobStream,
) -> Result<String, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        CLASS,
        |content, document, options| parse_from(content, document, options, stream),
    )
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    parse_from(
        content,
        document,
        options,
        BlobStream::segment(content.len() as u64),
    )
}

/// `MIFParser.parse` over `stream`.
pub(crate) fn parse_from(
    content: &[u8],
    document: &mut Document<'_>,
    options: Options<'_>,
    stream: BlobStream,
) -> Step {
    let Some(charset) = htmlcharset::detect(content) else {
        if content_type_has_charset(document.metadata) {
            return Err(Halt::unsupported(
                "MIFParser: a Content-Type charset parameter decides the encoding",
            ));
        }
        return Err(Halt::failed(
            "TikaException: Failed to detect the character encoding of a document",
        ));
    };
    let Some(text) = options.charsets.decode(charset, content) else {
        return Err(Halt::unsupported(format!(
            "MIFParser: the document is in {charset}, which froe cannot decode"
        )));
    };
    // `AutoDetectReader`: `mark(1)`, then a leading BOM is read past.
    let start = usize::from(text.first() == Some(&0xFEFF));
    let Some(line_end) = text[start..]
        .iter()
        .position(|&unit| unit == u16::from(b'\n') || unit == u16::from(b'\r'))
        .map(|at| start + at)
    else {
        // `readLine` reaches the end through a second fill, which drops the
        // mark (or returns null): the version check or `reset` throws.
        return Err(Halt::failed(
            "IOException: Mark invalid (the first line ends the input)",
        ));
    };
    check_version(&text[start..line_end])?;
    if !in_first_fill(content, &text, line_end, charset, options, stream)? {
        // `readLine` refilled past the read-ahead limit: `reset` throws.
        return Err(Halt::failed("IOException: Mark invalid"));
    }
    // `reader.reset()`: back to char 0. Then the metadata, before the head.
    document.metadata.set_name("Content-Encoding", charset);
    document
        .metadata
        .set_name("Content-Type", FIRST_SUPPORTED_TYPE);
    document.bytes_read = content.len() as u64;
    extractor::extract(&text, document)?;
    document.end_document()
}

/// Whether the first line's terminator, at char `line_end`, came with
/// `BufferedReader`'s first fill — `StreamDecoder.implRead` into 8192
/// chars.
///
/// The decoder asks the stream for 8192 bytes, and every Oak blob stream
/// returns `min(8192, length)` (the detector's `mark`/`reset` left it at
/// the start). It decodes them, and reads on only while its char buffer has
/// room and `available()` is positive: a stream answering the remaining
/// bytes lets it fill up to 8192 chars (8191 when a surrogate pair would
/// straddle the end, which cannot be a terminator) or the end; a
/// block-list stream (always 0) stops it after the chars that the first
/// 8192 bytes complete. A line terminator is never what an incomplete
/// trailing sequence decodes to, so the decode of those 8192 bytes alone
/// has the terminator at `line_end` exactly when the first fill has it.
fn in_first_fill(
    content: &[u8],
    text: &[u16],
    line_end: usize,
    charset: &str,
    options: Options<'_>,
    stream: BlobStream,
) -> Step<bool> {
    if line_end >= READER_BUFFER {
        return Ok(false);
    }
    if stream.available(1) > 0 || content.len() <= DECODER_BYTES {
        // Reads go on to the end, or there is nothing more to read.
        return Ok(true);
    }
    let Some(first) = options.charsets.decode(charset, &content[..DECODER_BYTES]) else {
        return Err(Halt::unsupported(format!(
            "MIFParser: the first 8192 bytes in {charset}, which froe cannot decode"
        )));
    };
    if first.len() <= line_end {
        return Ok(false);
    }
    if first[..=line_end] == text[..=line_end] {
        return Ok(true);
    }
    if first[..line_end] == text[..line_end] && first[line_end] == 0xFFFD {
        // The terminator's bytes are cut at byte 8192.
        return Ok(false);
    }
    Err(Halt::unsupported(format!(
        "MIFParser: {charset} decodes the first 8192 bytes differently alone"
    )))
}

/// `versionPattern.matcher(substringBefore(line, ">")).matches()` and
/// `Double.parseDouble(group(1)) >= 8`.
fn check_version(line: &[u16]) -> Step {
    let before = line
        .iter()
        .position(|&unit| unit == u16::from(b'>'))
        .map_or(line, |at| &line[..at]);
    let prefix: Vec<u16> = "<MIFFile ".encode_utf16().collect();
    let unsupported = || {
        Err(Halt::failed(
            "TikaException: Unsupported MIF File. Tika supports MIF version 8 and above.",
        ))
    };
    let Some(digits) = before.strip_prefix(prefix.as_slice()) else {
        return unsupported();
    };
    if !digits.iter().all(|&unit| (0x30..=0x39).contains(&unit)) {
        return unsupported();
    }
    if digits.is_empty() {
        return Err(Halt::failed("NumberFormatException: empty String"));
    }
    let significant: Vec<u16> = digits
        .iter()
        .copied()
        .skip_while(|&unit| unit == 0x30)
        .collect();
    let at_least_eight = significant.len() > 1 || significant.first().is_some_and(|&d| d >= 0x38);
    if at_least_eight {
        Ok(())
    } else {
        unsupported()
    }
}

/// Whether the `Content-Type` `AutoDetectReader` falls back on names a
/// charset parameter.
pub(crate) fn content_type_has_charset(metadata: &Metadata) -> bool {
    metadata.get("Content-Type").is_some_and(|value| {
        value
            .as_bytes()
            .windows(7)
            .any(|window| window.eq_ignore_ascii_case(b"charset"))
    })
}
