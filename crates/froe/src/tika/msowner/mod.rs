//! Tika 1.28.5's `microsoft.MSOwnerFileParser`: the owner of a Word or
//! Excel lock file (`~$name`), as metadata.
//!
//! The file is a 54-byte chunk — a length byte and that many US-ASCII
//! bytes — then a length byte, a zero byte and the name again in UTF-16LE.
//! The parser sets `TikaCoreProperties.MODIFIER` (`meta:last-author` and
//! `Last-Author`) from each and writes no body text: what Oak indexes is
//! the XHTML head, or `TextExtractionError` when the file is malformed.

use super::metadata::{Metadata, Property};
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};

/// `ASCII_CHUNK_LENGTH`.
const ASCII_CHUNK_LENGTH: usize = 54;

/// `TikaCoreProperties.MODIFIER`.
const MODIFIER: Property = Property::composite(
    Property::text("meta:last-author"),
    &[Property::text("Last-Author")],
);

/// The text the image's Tika writes for an owner file: `content` parsed as
/// `media_type` (`application/x-ms-owner`) by `MSOwnerFileParser`, as
/// [`super::parse`] does.
///
/// # Errors
///
/// As [`super::parse`]: [`ExtractionError::Failed`] when the image's parse
/// throws, [`ExtractionError::Unsupported`] when the caller's charsets
/// lack UTF-16LE.
pub fn parse_ms_owner(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.microsoft.MSOwnerFileParser",
        parse,
    )
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    // `IOUtils.readFully(stream, asciiNameBytes)`: EOFException.
    let Some(chunk) = content.get(..ASCII_CHUNK_LENGTH) else {
        document.bytes_read = content.len() as u64;
        return Err(Halt::failed(
            "EOFException: the 54-byte name chunk is truncated",
        ));
    };
    document.bytes_read = ASCII_CHUNK_LENGTH as u64;
    // A signed byte: 0x80 and above are negative.
    let ascii_length = i32::from(chunk[0].cast_signed());
    if ascii_length < 0 {
        return Err(Halt::failed(
            "TikaException: ascii name length must be >= 0",
        ));
    }
    let ascii_length = ascii_length.unsigned_abs() as usize;
    // `new String(asciiNameBytes, 1, asciiNameLength, US_ASCII)` throws
    // for 54, which passes the `> 54` check.
    let Some(ascii) = chunk.get(1..=ascii_length) else {
        return Err(Halt::failed(
            "StringIndexOutOfBoundsException: the ascii name runs past the chunk",
        ));
    };
    let ascii_name = us_ascii(ascii);
    document.metadata.set(&MODIFIER, &ascii_name);
    // `stream.read()`: -1 at the end, which no length equals.
    let unicode_length = content
        .get(ASCII_CHUNK_LENGTH)
        .map(|&byte| usize::from(byte));
    if unicode_length != Some(ascii_length) {
        document.bytes_read = content.len().min(ASCII_CHUNK_LENGTH + 1) as u64;
        return Err(Halt::failed(
            "TikaException: Ascii name length should be the same as the unicode length",
        ));
    }
    // The byte after the length is skipped whatever it is, or not there.
    let start = (ASCII_CHUNK_LENGTH + 2).min(content.len());
    let Some(unicode) = content.get(start..start + 2 * ascii_length) else {
        document.bytes_read = content.len() as u64;
        return Err(Halt::failed("EOFException: the unicode name is truncated"));
    };
    document.bytes_read = (start + unicode.len()) as u64;
    let unicode_name = decode(options, "UTF-16LE", unicode)?;
    document.metadata.set(&MODIFIER, &unicode_name);
    document.end_document()
}

/// `new String(bytes, US_ASCII)`: JDK 21's `String` decodes US-ASCII
/// itself (`String.decodeASCII`), every byte above 0x7F becoming U+FFFD.
pub(crate) fn us_ascii(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| {
            if byte.is_ascii() {
                char::from(byte)
            } else {
                '\u{FFFD}'
            }
        })
        .collect()
}

/// `new String(bytes, charset)` through the caller's JDK decoders.
fn decode(options: Options<'_>, charset: &str, bytes: &[u8]) -> Step<String> {
    options
        .charsets
        .decode(charset, bytes)
        .map(|units| String::from_utf16_lossy(&units))
        .ok_or_else(|| Halt::unsupported(format!("the {charset} decoder is not available")))
}
