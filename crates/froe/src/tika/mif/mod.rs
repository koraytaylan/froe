//! Tika 1.28.5's `MIFParser` (`org.apache.tika.parser.mif`): Adobe
//! `FrameMaker` Interchange Format.
//!
//! `MIFParser.parse` opens an `AutoDetectReader` before anything else. The
//! image's only answering detector is `HtmlEncodingDetector`
//! (`tika::htmlcharset`): a file without a usable `<meta charset>` in
//! its first 8192 bytes falls back on the `charset` parameter of its
//! `Content-Type` (`MediaType.parse`, `CharsetUtils.forName`); without
//! one that resolves it throws `TikaException("Failed to detect the
//! character encoding of a document")`, with no text. Otherwise the input
//! is read in that charset by an `InputStreamReader` (the JDK's `REPLACE`
//! decoding, as many bytes per read as the stream's `available()` lets it)
//! under a `BufferedReader`; a leading U+FEFF is skipped once.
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
use super::sink::{Document, Halt, InputEnd, Step};
use super::{ExtractionError, Options, htmlcharset};
use crate::java_charset::Charset;
use crate::java_charset::stream::{Availability, ByteStream, TextReader};
use crate::tika_text::html_encoding::charset_for_name;
use crate::tika_text::media_type::MediaType;
use std::rc::Rc;

/// `MIFParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.mif.MIFParser";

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
/// reader mark, element nesting past `SecureContentHandler`'s limit).
///
/// The binary is read as the segment store without a data store hands it
/// over ([`BlobStream::segment`]); [`parse_mif_from`] takes another stream.
pub fn parse_mif(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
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
) -> Result<super::JavaString, ExtractionError> {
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
    _options: Options<'_>,
    stream: BlobStream,
) -> Step {
    let Some(charset) = detect_charset(content, document.metadata) else {
        return Err(Halt::failed(
            "TikaException: Failed to detect the character encoding of a document",
        ));
    };
    let availability = match stream {
        BlobStream::Remaining => Availability::Remaining,
        BlobStream::BlockList => Availability::Zero,
    };
    // Over a zip entry the stream ends, or throws, as the entry does.
    let entry = document.input.end != InputEnd::Ends;
    let bytes = if entry {
        ByteStream::entry(
            content,
            document.input.end == InputEnd::Throws,
            Rc::clone(&document.input.past_end),
        )
    } else {
        ByteStream::new(content, availability)
    };
    let mut reader = TextReader::new(bytes, charset.new_decoder());
    let threw = |reader: &TextReader<'_>| reader.input().threw();
    // `AutoDetectReader`: `mark(1)`, then a leading BOM is read past.
    reader.mark(1);
    if reader.read() != Some(0xFEFF) {
        // Back to the mark just set, which nothing invalidated.
        reader.reset().ok();
    }
    // `readLine`: the units up to a terminator or the end; `null` at the
    // end, which `substringBefore` passes on and the matcher rejects.
    let mut line = Vec::new();
    let mut ended = false;
    while let Some(unit) = reader.read() {
        if unit == u16::from(b'\n') || unit == u16::from(b'\r') {
            ended = true;
            break;
        }
        line.push(unit);
    }
    if threw(&reader) {
        return Err(Halt::failed(ENTRY_THREW));
    }
    if line.is_empty() && !ended {
        return Err(Halt::failed(
            "NullPointerException: the version line is null",
        ));
    }
    check_version(&line)?;
    // `reader.reset()`: the mark is lost once `readLine` refilled.
    reader
        .reset()
        .map_err(|_| Halt::failed("IOException: Mark invalid"))?;
    // The metadata, before the head.
    document
        .metadata
        .set_name("Content-Encoding", charset.name());
    document
        .metadata
        .set_name("Content-Type", FIRST_SUPPORTED_TYPE);
    document.bytes_read = content.len() as u64;
    extractor::extract(&mut reader, content.len() as u64, entry, document)?;
    if threw(&reader) {
        return Err(Halt::failed(ENTRY_THREW));
    }
    if entry {
        document.bytes_read = content.len() as u64;
        document.input.past_end.set(true);
    }
    document.end_document()
}

/// The `IOException` of a read past a zip entry whose end throws.
const ENTRY_THREW: &str = "IOException: the zip entry's read threw";

/// `AutoDetectReader.detect`: what the image's one answering encoding
/// detector (`HtmlEncodingDetector`) finds, else the `charset` parameter
/// of the `Content-Type` (`MediaType.parse`) as `CharsetUtils.forName`
/// resolves it; `None` where both fail (`TikaException`).
fn detect_charset(content: &[u8], metadata: &Metadata) -> Option<Charset> {
    if let Some(name) = htmlcharset::detect(content) {
        return Some(Charset::fixed(name));
    }
    let content_type = MediaType::parse_any(metadata.get("Content-Type")?)?;
    charset_for_name(content_type.parameter("charset")?)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::java_charset::JdkCharsets;

    #[test]
    fn large_stream_of_blank_lines_completes_streaming() {
        let header = b"<MIFFile 9>\n";
        let footer = b"<Para\n <ParaLine\n  <String `ok'>\n > # end of ParaLine\n> # end of Para\n";
        let blank_lines = 2_000_000_usize;
        let mut content = Vec::with_capacity(header.len() + blank_lines + footer.len());
        content.extend_from_slice(header);
        content.resize(header.len() + blank_lines, b'\n');
        content.extend_from_slice(footer);

        let mut metadata = Metadata::new();
        metadata.set_name("Content-Type", "application/vnd.mif; charset=UTF-8");
        let mut document = Document::new(&mut metadata, None);
        document.input.end = InputEnd::EntryEnds;
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let outcome = parse_from(&content, &mut document, options, BlobStream::Remaining);
        let text = document.finish(outcome).unwrap();
        assert_eq!(text, "\n\n\n\n\n\nok\n");
        assert_eq!(metadata.get("PageCount"), Some("0"));
        assert_eq!(metadata.get("TotalPageCount"), Some("0"));
    }
}
