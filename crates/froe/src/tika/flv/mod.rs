//! Tika 1.28.5's `FLVParser` (`org.apache.tika.parser.video`): the
//! metadata of Flash video files.
//!
//! The parser writes no text: the output is the XHTML head, one newline per
//! metadata value and the `dc:title` value, so what matters is which names
//! it sets, the title, and whether it throws. It checks the `FLV` signature,
//! version 1, a 9-byte header and a zero first previous-tag size — each
//! mismatch a `TikaException` — then sets `Content-Type`, `hasVideo` and
//! `hasAudio`, and walks the tags. A script-data tag (type 0x12) is read
//! whole (zero-padded when the input ends first) and two AMF0 values are
//! read from it (`amf`); when the second is an object or ECMA array, each
//! entry with a non-null value is set as metadata by its `toString`. Other
//! tags are skipped byte by byte. A previous-tag size that does not match
//! ends the walk; the end of the input ends it only where a tag would
//! start — anywhere else it throws `EOFException`.

mod amf;

use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options, Undecidable};
use amf::{AmfError, Reader, Value};

/// `FLVParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.video.FLVParser";
/// `TYPE_METADATA`: a script-data tag.
const TYPE_METADATA: i32 = 0x12;

/// The text the image's Tika writes for a Flash video parsed as
/// `media_type` (`video/x-flv`), with `metadata` changed as Tika changes
/// it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws: a header that
/// is not FLV version 1, or an input that ends inside a tag or an AMF
/// value; [`ExtractionError::Unsupported`] for a key the caller's
/// [`crate::tika::JavaCharsets`] cannot decode, a value whose `toString`
/// froe does not reproduce (a date before the Gregorian cutover, a
/// `HashMap` bin turned into a tree), or values nested deeper than the
/// JVM's stack is known to allow.
pub fn parse_flv(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The input as `FLVParser`'s `DataInputStream` reads it.
struct Input<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Input<'a> {
    /// `read()`: -1 at the end.
    fn read(&mut self) -> i32 {
        match self.data.get(self.position) {
            Some(&byte) => {
                self.position += 1;
                i32::from(byte)
            }
            None => -1,
        }
    }

    /// `readUnsignedByte`: `EOFException` at the end.
    fn unsigned_byte(&mut self) -> Step<u32> {
        match self.read() {
            -1 => Err(eof()),
            byte => Ok(byte.cast_unsigned()),
        }
    }

    /// `readUInt24`.
    fn uint24(&mut self) -> Step<u32> {
        let mut value = 0;
        for _ in 0..3 {
            value = (value << 8) | self.unsigned_byte()?;
        }
        Ok(value)
    }

    /// `readUInt32`.
    fn uint32(&mut self) -> Step<u32> {
        let mut value = 0;
        for _ in 0..4 {
            value = (value << 8) | self.unsigned_byte()?;
        }
        Ok(value)
    }

    /// `stream.read(buf, off, len)` until `length` bytes or the end.
    fn up_to(&mut self, length: usize) -> &'a [u8] {
        let take = length.min(self.data.len() - self.position);
        let bytes = &self.data[self.position..self.position + take];
        self.position += take;
        bytes
    }
}

/// The `EOFException` of a read past the end.
fn eof() -> Halt {
    Halt::failed("EOFException")
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    let mut input = Input {
        data: content,
        position: 0,
    };
    // `checkSignature`, which stops at the first mismatch.
    if !(input.read() == i32::from(b'F')
        && input.read() == i32::from(b'L')
        && input.read() == i32::from(b'V'))
    {
        return Err(Halt::failed("TikaException: FLV signature not detected"));
    }
    let version = input.unsigned_byte()?;
    if version != 1 {
        return Err(Halt::failed(format!(
            "TikaException: Unpexpected FLV version: {version}"
        )));
    }
    let type_flags = input.unsigned_byte()?;
    let header_length = input.uint32()?;
    if header_length != 9 {
        return Err(Halt::failed(format!(
            "TikaException: Unpexpected FLV header length: {header_length}"
        )));
    }
    if input.uint32()? != 0 {
        return Err(Halt::failed(
            "TikaException: Unpexpected FLV first previous block size",
        ));
    }
    let metadata = &mut *document.metadata;
    metadata.set_name("Content-Type", "video/x-flv");
    metadata.set_name("hasVideo", &(type_flags & 4 != 0).to_string());
    metadata.set_name("hasAudio", &(type_flags & 1 != 0).to_string());
    loop {
        let kind = input.read();
        if kind == -1 {
            break;
        }
        let length = input.uint24()?;
        input.uint32()?;
        input.uint24()?;
        let length_bytes = usize::try_from(length).unwrap_or(usize::MAX);
        if kind == TYPE_METADATA {
            let mut bytes = input.up_to(length_bytes).to_vec();
            bytes.resize(length_bytes, 0);
            script_data(&bytes, metadata, options)?;
        } else {
            if content.len() - input.position < length_bytes {
                return Err(eof());
            }
            input.position += length_bytes;
        }
        if input.uint32()? != length + 11 {
            break;
        }
    }
    document.bytes_read = input.position as u64;
    document.end_document()
}

/// A script-data tag: the second of two AMF values, set as metadata when it
/// is a map.
fn script_data(bytes: &[u8], metadata: &mut Metadata, options: Options<'_>) -> Step {
    let mut reader = Reader::new(bytes, options);
    let read = |reader: &mut Reader<'_, '_>| -> Step<Value> {
        reader.value(-1, 0).map_err(|error| match error {
            AmfError::Eof => eof(),
            AmfError::Unsupported(reason) => Halt::unsupported(reason),
            AmfError::StackDepth(reason) => Halt::undecidable(Undecidable::StackDepth, reason),
        })
    };
    read(&mut reader)?;
    let Value::Map(entries) = read(&mut reader)? else {
        return Ok(());
    };
    let Some(entries) = entries else {
        return Err(Halt::unsupported(
            "an AMF map whose HashMap bin became a tree",
        ));
    };
    for (key, value) in &entries {
        if *value == Value::Null {
            continue;
        }
        let Some(text) = amf::to_java_string(value) else {
            return Err(Halt::unsupported(
                "an AMF value whose toString froe does not reproduce",
            ));
        };
        metadata.set_name(
            &String::from_utf16_lossy(key),
            &String::from_utf16_lossy(&text),
        );
    }
    Ok(())
}
