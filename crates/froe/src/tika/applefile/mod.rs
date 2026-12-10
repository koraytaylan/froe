//! Tika 1.28.5's `apple.AppleSingleFileParser`: an `AppleSingle` file's
//! entries, its data fork handed to an embedded parse.
//!
//! The embedded metadata carries no `Content-Type` (only
//! `tika:origResourceName`, from the real-name entry), so Oak's
//! `TypeDetector` makes the data fork `application/octet-stream`, which
//! `EmptyParser` takes: the output is the container's head alone, or the
//! parse fails on a malformed header.

use super::embedded::parse_embedded;
use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};

/// The text the image's Tika writes for an `AppleSingle` file: `content`
/// parsed as `media_type` (`application/applefile`) by
/// `AppleSingleFileParser`, as [`super::parse`] does.
///
/// # Errors
///
/// As [`super::parse`].
pub fn parse_applefile(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.apple.AppleSingleFileParser",
        parse,
    )
}

/// `MAX_FIELD_LENGTH`.
const MAX_FIELD_LENGTH: i64 = 1 << 30;

/// `DATA_FORK`.
const DATA_FORK: i64 = 1;

/// `REAL_NAME`.
const REAL_NAME: i64 = 3;

/// `TikaCoreProperties.ORIGINAL_RESOURCE_NAME`.
const ORIGINAL_RESOURCE_NAME: &str = "tika:origResourceName";

/// An entry descriptor: `FieldInfo`.
#[derive(Clone, Copy)]
struct Field {
    id: i64,
    offset: i64,
    length: i64,
}

/// The stream, its position the parser's `bytesRead`.
struct Stream<'a> {
    content: &'a [u8],
    position: usize,
    /// Raised once a read asks past the data.
    past_end: std::rc::Rc<std::cell::Cell<bool>>,
}

impl<'a> Stream<'a> {
    /// `n` bytes (`readFully`, `EndianUtils`), or the parse fails at the
    /// end of the input.
    fn take(&mut self, n: usize) -> Step<&'a [u8]> {
        if self.content.len() - self.position < n {
            self.past_end.set(true);
            return Err(Halt::failed("EOFException in AppleSingleFileParser"));
        }
        self.position += n;
        Ok(&self.content[self.position - n..self.position])
    }

    /// `IOUtils.skipFully`: negative counts are an `IllegalArgumentException`.
    fn skip(&mut self, n: i64) -> Step {
        let Ok(n) = usize::try_from(n) else {
            return Err(Halt::failed(
                "IllegalArgumentException: Bytes to skip must not be negative",
            ));
        };
        self.take(n).map(|_| ())
    }

    /// `readUIntBE`.
    fn unsigned(&mut self) -> Step<i64> {
        let bytes = self.take(4)?;
        Ok(i64::from(u32::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3],
        ])))
    }
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    let mut stream = Stream {
        content,
        position: 0,
        past_end: std::rc::Rc::clone(&document.input.past_end),
    };
    // `readThroughNumEntries`: magic, version, filler, count.
    stream.take(4)?;
    let version = stream.unsigned()?;
    if version != 0x0002_0000 {
        return Err(Halt::failed(format!(
            "TikaException: Version should have been 0x00020000, but was:{}",
            version as u32 as i32
        )));
    }
    stream.skip(16)?;
    let count = stream.take(2)?;
    let count = i16::from_be_bytes([count[0], count[1]]);
    // `new ArrayList<>(numEntries)`.
    let Ok(count) = usize::try_from(count) else {
        return Err(Halt::failed("IllegalArgumentException: Illegal Capacity"));
    };
    let mut fields = Vec::with_capacity(count);
    for _ in 0..count {
        let id = stream.unsigned()?;
        let offset = stream.unsigned()?;
        let length = stream.unsigned()?;
        fields.push(Field { id, offset, length });
    }
    if fields.is_empty() {
        return Err(Halt::failed(
            "TikaException: AppleSingleFile missing field info",
        ));
    }
    // `Collections.sort`: stable.
    fields.sort_by_key(|field| field.offset);
    let mut embedded = Metadata::new();
    let mut read = stream.position as i64;
    for field in &fields {
        let diff = field.offset - read;
        stream.skip(diff)?;
        read += diff;
        if field.id == REAL_NAME {
            if field.length > MAX_FIELD_LENGTH {
                return Err(Halt::failed("TikaMemoryLimitException"));
            }
            // `new byte[length]` then `readFully`: a length past the input
            // fails either way (`OutOfMemoryError` or `EOFException`).
            let name = stream.take(usize::try_from(field.length).unwrap_or(usize::MAX))?;
            let name: String = name
                .iter()
                .map(|&byte| {
                    if byte.is_ascii() {
                        char::from(byte)
                    } else {
                        '\u{FFFD}'
                    }
                })
                .collect();
            embedded.set_name(ORIGINAL_RESOURCE_NAME, &name);
            read += field.length;
        } else if field.id != DATA_FORK {
            stream.skip(field.length)?;
            read += field.length;
        }
    }
    document.bytes_read = stream.position as u64;
    if let Some(data) = fields.iter().find(|field| field.id == DATA_FORK) {
        stream.skip(data.offset - read)?;
        parse_embedded(
            document,
            &content[stream.position..],
            &mut embedded,
            false,
            options,
        )?;
    }
    document.end_document()
}
