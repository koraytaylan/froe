//! Tika 1.28.5's `mbox.MboxParser`: each `From ` record of a Unix mailbox
//! handed, as `message/rfc822`, to an embedded parse.
//!
//! The mailbox is read as windows-1252 lines (`BufferedReader.readLine`:
//! LF, CR or CRLF end a line); a message is its lines after the `From `
//! line, each re-encoded in windows-1252 (the five bytes that charset
//! leaves undefined come back as `?`) and ended with LF. The embedded
//! parse resolves `message/rfc822` (`RFC822Parser` does not link: mime4j is
//! absent) through its supertypes to `TextAndCSVParser`, which reads the
//! message in the charset its encoding detectors find — only
//! `HtmlEncodingDetector` works in the image (`tika::htmlcharset`). A message it
//! cannot read throws a `TikaException` the extractor swallows, leaving
//! the `package-entry` div empty; one it reads becomes a paragraph of the
//! decoded message. froe hands the message to `registry`, which resolves
//! the type to `TextAndCSVParser` and reads it with `message_text`.

use super::embedded::parse_embedded;
use super::htmlcharset;
use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};

/// The text the image's Tika writes for a mailbox: `content` parsed as
/// `media_type` (`application/mbox`) by `MboxParser`, as [`super::parse`]
/// does.
///
/// # Errors
///
/// As [`super::parse`].
pub fn parse_mbox(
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
        "org.apache.tika.parser.mbox.MboxParser",
        parse,
    )
}

/// `MBOX_RECORD_DIVIDER`.
const DIVIDER: &[u8] = b"From ";

/// `MAIL_MAX_SIZE`.
const MAIL_MAX_SIZE: usize = 50_000_000;

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    // The bytes windows-1252 leaves undefined decode to U+FFFD, which
    // `getBytes("windows-1252")` writes back as `?`.
    let mut undefined = [false; 256];
    for (byte, slot) in (0..=255u8).zip(undefined.iter_mut()) {
        let Some(units) = options.charsets.decode("windows-1252", &[byte]) else {
            return Err(Halt::unsupported(
                "the windows-1252 decoder is not available",
            ));
        };
        *slot = units == [0xFFFD];
    }
    document
        .metadata
        .set_name("Content-Type", "application/mbox");
    document
        .metadata
        .set_name("Content-Encoding", "windows-1252");
    let mut lines = Lines {
        content,
        position: 0,
    };
    // `curLine.startsWith` on the first `readLine`, never null: the input
    // is not empty.
    let mut current = lines.next();
    while let Some(line) = current {
        if !line.starts_with(DIVIDER) {
            current = lines.next();
            continue;
        }
        current = lines.next();
        let Some(mut line) = current else {
            break;
        };
        let mut message = Vec::new();
        loop {
            message.extend(line.iter().map(|&byte| {
                if undefined[usize::from(byte)] {
                    b'?'
                } else {
                    byte
                }
            }));
            message.push(b'\n');
            current = lines.next();
            match current {
                Some(next) if !next.starts_with(DIVIDER) && message.len() < MAIL_MAX_SIZE => {
                    line = next;
                }
                _ => break,
            }
        }
        document.bytes_read = lines.position as u64;
        message_entry(document, &message, options)?;
    }
    document.end_document()
}

/// `parseEmbedded(messageStream, xhtml, mailMetadata, true)`: the
/// `package-entry` div (no `resourceName`, so no heading) around the
/// embedded parse of `message/rfc822`. The header metadata `MboxParser`
/// also collects there (a `Content-Type` header only adds a second value)
/// chooses nothing and never reaches the output.
fn message_entry(document: &mut Document<'_>, message: &[u8], options: Options<'_>) -> Step {
    let mut metadata = Metadata::new();
    metadata.set_name("Content-Type", "message/rfc822");
    parse_embedded(document, message, &mut metadata, true, options)
}

/// `TextAndCSVParser.parse` of an mbox message (`Content-Type`
/// `message/rfc822`, the only input this is proven on): `AutoDetectReader`
/// reads it in the charset `HtmlEncodingDetector` finds and throws
/// `TikaException` without one; the text then forms one paragraph.
pub(crate) fn message_text(
    message: &[u8],
    document: &mut Document<'_>,
    options: Options<'_>,
) -> Step {
    let Some(name) = htmlcharset::detect(message) else {
        return Err(Halt::failed(
            "TikaException: Failed to detect the character encoding of a document",
        ));
    };
    let Some(mut text) = options.charsets.decode(name, message) else {
        return Err(Halt::unsupported(format!(
            "the {name} decoder is not available"
        )));
    };
    // The reader has read the whole message by the time the text is out.
    document.bytes_read = message.len() as u64;
    // `AutoDetectReader` drops a leading byte order mark.
    if text.first() == Some(&0xFEFF) {
        text.remove(0);
    }
    document.start("p")?;
    document.characters(&text)?;
    document.end("p")?;
    document.end_document()
}

/// `BufferedReader.readLine` over the bytes (windows-1252 maps CR and LF
/// to themselves).
struct Lines<'a> {
    content: &'a [u8],
    position: usize,
}

impl<'a> Lines<'a> {
    /// The next line, without its terminator.
    fn next(&mut self) -> Option<&'a [u8]> {
        let rest = &self.content[self.position..];
        if rest.is_empty() {
            return None;
        }
        let length = rest.iter().position(|&byte| matches!(byte, b'\n' | b'\r'));
        let Some(length) = length else {
            self.position = self.content.len();
            return Some(rest);
        };
        let terminator = if rest[length..].starts_with(b"\r\n") {
            2
        } else {
            1
        };
        self.position += length + terminator;
        Some(&rest[..length])
    }
}
