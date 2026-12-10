//! The byte stream Xerces reads and the `Reader`s it decodes it with:
//! `XMLEntityManager.RewindableInputStream` and the `impl.io` readers
//! (`UTF8Reader`, `UTF16Reader`, `UCSReader`, `ASCIIReader`), plus the
//! `java.io` readers for every other charset and the `StringReader` of an
//! internal entity.
//!
//! How many bytes each `read` returns decides how many characters each
//! buffer load gets, and so where Xerces splits character data into
//! `characters` calls; the readers are ported to the byte.

use super::Error;
use super::java_reader::{BufferedReader, ByteSource, InputStreamReader};
use super::sax::SaxError;
use crate::tika::sink::{Input, InputEnd};

/// A Java `InputStream`, as Xerces reads the document.
pub(crate) trait ByteStream {
    /// `read(b, 0, b.length)`: how many bytes were read into `buf`, `None`
    /// at the end of the stream.
    ///
    /// # Errors
    ///
    /// An `IOException` of the stream, as [`SaxError::Other`].
    fn read(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaxError>;

    /// `available()`.
    fn available(&self) -> usize;
}

/// A `ByteArrayInputStream` (under `TikaInputStream`): every read gets all
/// it asks for while bytes remain.
pub(crate) struct SliceStream<'a> {
    bytes: &'a [u8],
    position: usize,
    input: Input,
}

impl<'a> SliceStream<'a> {
    /// A stream over `bytes`.
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self::with_input(bytes, Input::default())
    }

    /// A stream over `bytes` that ends as `input` says (a zip entry's
    /// `TikaInputStream` reads on while the zip stream has more, so a
    /// read asking past the data meets the zip stream's end: `-1`, or its
    /// throw).
    pub(crate) fn with_input(bytes: &'a [u8], input: Input) -> Self {
        Self {
            bytes,
            position: 0,
            input,
        }
    }
}

impl ByteStream for SliceStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaxError> {
        if buf.len() > self.bytes.len() - self.position && self.input.end != InputEnd::Ends {
            self.input.past_end.set(true);
            if self.input.end == InputEnd::Throws {
                return Err(SaxError::Other(
                    "IOException: the zip entry's read threw".into(),
                ));
            }
        }
        if self.position >= self.bytes.len() {
            return Ok(None);
        }
        let count = buf.len().min(self.bytes.len() - self.position);
        buf[..count].copy_from_slice(&self.bytes[self.position..self.position + count]);
        self.position += count;
        Ok(Some(count))
    }

    fn available(&self) -> usize {
        let rest = self.bytes.len().saturating_sub(self.position);
        match self.input.end {
            InputEnd::Ends => rest,
            InputEnd::EntryEnds => rest + usize::from(!self.input.past_end.get()),
            InputEnd::Throws => rest + 1,
        }
    }
}

/// `XMLEntityManager.DEFAULT_XMLDECL_BUFFER_SIZE`: the rewind buffer's
/// initial size.
const REWIND_BUFFER_SIZE: usize = 64;
/// `Entity.ScannedEntity.DEFAULT_XMLDECL_BUFFER_SIZE`: the first direct
/// read while the XML declaration is scanned.
const XMLDECL_CHUNK: usize = 28;

/// `XMLEntityManager.RewindableInputStream` over the document's stream,
/// counting the bytes the stream hands out (`TikaInputStream`'s position).
pub(super) struct Rewindable<'s> {
    stream: &'s mut dyn ByteStream,
    data: Vec<u8>,
    end_offset: Option<usize>,
    offset: usize,
    length: usize,
    mark: usize,
    /// Bytes the underlying stream returned so far.
    pub(super) total: u64,
}

impl<'s> Rewindable<'s> {
    /// A rewindable stream over `stream`.
    pub(super) fn new(stream: &'s mut dyn ByteStream) -> Self {
        Self {
            stream,
            data: Vec::with_capacity(REWIND_BUFFER_SIZE),
            end_offset: None,
            offset: 0,
            length: 0,
            mark: 0,
            total: 0,
        }
    }

    fn underlying_read(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Error> {
        let read = self.stream.read(buf).map_err(Error::Sax)?;
        if let Some(count) = read {
            self.total += count as u64;
        }
        Ok(read)
    }

    fn underlying_read_byte(&mut self) -> Result<i32, Error> {
        let mut byte = [0_u8; 1];
        loop {
            match self.underlying_read(&mut byte)? {
                None => return Ok(-1),
                Some(1) => return Ok(i32::from(byte[0])),
                // `InputStream.read()` blocks until a byte is there.
                Some(_) => {}
            }
        }
    }

    /// `readAndBuffer()`.
    pub(super) fn read_and_buffer(&mut self) -> Result<i32, Error> {
        let byte = self.underlying_read_byte()?;
        if byte == -1 {
            self.end_offset = Some(self.offset);
            return Ok(-1);
        }
        self.data.truncate(self.length);
        self.data.push(byte as u8);
        self.length += 1;
        self.offset += 1;
        Ok(byte)
    }

    /// `read()`, as the current entity's `mayReadChunks` allows.
    pub(super) fn read_byte(&mut self, may_read_chunks: bool) -> Result<i32, Error> {
        if self.offset < self.length {
            let byte = self.data[self.offset];
            self.offset += 1;
            return Ok(i32::from(byte));
        }
        if self.end_offset == Some(self.offset) {
            return Ok(-1);
        }
        if may_read_chunks {
            return self.underlying_read_byte();
        }
        self.read_and_buffer()
    }

    /// `read(b, 0, len)`, with the current entity's chunk flags.
    pub(super) fn read(
        &mut self,
        buf: &mut [u8],
        len: usize,
        may_read_chunks: bool,
        xml_decl_chunk_read: &mut bool,
    ) -> Result<Option<usize>, Error> {
        let bytes_left = self.length - self.offset;
        if bytes_left == 0 {
            if self.end_offset == Some(self.offset) {
                return Ok(None);
            }
            if may_read_chunks || !*xml_decl_chunk_read {
                let mut len = len;
                if !*xml_decl_chunk_read {
                    *xml_decl_chunk_read = true;
                    len = XMLDECL_CHUNK;
                }
                if len > buf.len() {
                    return Err(Error::Runtime(
                        "IndexOutOfBoundsException: read past the reader's buffer".into(),
                    ));
                }
                return self.underlying_read(&mut buf[..len]);
            }
            let byte = self.read_and_buffer()?;
            if byte == -1 {
                self.end_offset = Some(self.offset);
                return Ok(None);
            }
            buf[0] = byte as u8;
            return Ok(Some(1));
        }
        let len = if len < bytes_left {
            if len == 0 {
                return Ok(Some(0));
            }
            len
        } else {
            bytes_left
        };
        buf[..len].copy_from_slice(&self.data[self.offset..self.offset + len]);
        self.offset += len;
        Ok(Some(len))
    }

    /// `skip(n)` within the rewind buffer, as the BOM skips use it.
    pub(super) fn skip(&mut self, n: usize) {
        let bytes_left = self.length - self.offset;
        self.offset += n.min(bytes_left);
    }

    /// `reset()`.
    pub(super) fn reset(&mut self) {
        self.offset = self.mark;
    }

    /// `available()`: `-1` at the end.
    pub(super) fn available(&self, may_read_chunks: bool) -> i64 {
        let bytes_left = self.length - self.offset;
        if bytes_left == 0 {
            if self.end_offset == Some(self.offset) {
                return -1;
            }
            return if may_read_chunks {
                self.stream.available() as i64
            } else {
                0
            };
        }
        bytes_left as i64
    }
}

/// The `Reader` of a scanned entity.
pub(super) enum Reader {
    /// `impl.io.UTF8Reader`.
    Utf8 {
        /// `fBuffer`.
        buffer: Vec<u8>,
        /// `fOffset`: bytes kept from the last read.
        kept: usize,
    },
    /// `impl.io.UTF16Reader`.
    Utf16 {
        /// Big-endian.
        big_endian: bool,
    },
    /// `impl.io.UCSReader`.
    Ucs(Box<Ucs>),
    /// `impl.io.ASCIIReader`.
    Ascii,
    /// `java.io.InputStreamReader` (its `StreamDecoder`) over a JDK
    /// charset, perhaps inside a `BufferedReader`.
    Java(Box<JavaReader>),
    /// `java.io.StringReader` of an internal entity's text.
    Text {
        /// The entity's replacement text.
        text: Vec<u16>,
        /// The next character to hand out.
        position: usize,
    },
}

/// `XMLEntityManager.DEFAULT_BUFFER_SIZE`, the readers' byte buffers.
pub(super) const BUFFER_SIZE: usize = 8192;

/// `new InputStreamReader(stream, charset)`, which
/// `XMLEntityManager.createReader` wraps in a `BufferedReader`.
pub(super) struct JavaReader {
    /// The `InputStreamReader`'s `StreamDecoder`.
    pub(super) decoder: InputStreamReader,
    /// The `BufferedReader` around it, if any.
    pub(super) buffered: Option<BufferedReader>,
}

/// What a reader read: like `Reader.read`, `-1` at the end.
pub(super) struct ReadContext<'r, 's> {
    pub(super) stream: &'r mut Rewindable<'s>,
    pub(super) may_read_chunks: bool,
    pub(super) xml_decl_chunk_read: &'r mut bool,
}

impl ByteSource for ReadContext<'_, '_> {
    fn read_bytes(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Error> {
        let len = buf.len();
        self.read(buf, len)
    }

    fn available(&mut self) -> i64 {
        self.stream.available(self.may_read_chunks)
    }
}

impl ReadContext<'_, '_> {
    fn read(&mut self, buf: &mut [u8], len: usize) -> Result<Option<usize>, Error> {
        self.stream
            .read(buf, len, self.may_read_chunks, self.xml_decl_chunk_read)
    }

    fn read_byte(&mut self) -> Result<i32, Error> {
        self.stream.read_byte(self.may_read_chunks)
    }
}

/// A `UCSReader`'s encoding and byte buffer.
pub(super) struct Ucs {
    /// Four bytes a character (else two).
    four: bool,
    /// Big-endian.
    big_endian: bool,
    /// `fBuffer`.
    buffer: Box<[u8]>,
    /// How much of `fBuffer` this reader has written: past it, the buffer
    /// holds whatever its last user on the thread left there.
    written: usize,
}

impl Reader {
    /// A `UCSReader`.
    /// `fresh` for a `StAX` reader's own new buffer, all zeros.
    pub(super) fn ucs(four: bool, big_endian: bool, fresh: bool) -> Self {
        Self::Ucs(Box::new(Ucs {
            four,
            big_endian,
            buffer: vec![0; BUFFER_SIZE].into_boxed_slice(),
            written: if fresh { BUFFER_SIZE } else { 0 },
        }))
    }

    /// A `UTF8Reader`.
    pub(super) fn utf8() -> Self {
        Self::Utf8 {
            buffer: vec![0; BUFFER_SIZE],
            kept: 0,
        }
    }

    /// `read(ch, offset, length)`.
    pub(super) fn read(
        &mut self,
        context: &mut ReadContext<'_, '_>,
        ch: &mut [u16],
        offset: usize,
        length: usize,
    ) -> Result<i32, Error> {
        match self {
            Self::Utf8 { buffer, kept } => read_utf8(context, buffer, kept, ch, offset, length),
            Self::Utf16 { big_endian } => read_utf16(context, *big_endian, ch, offset, length),
            Self::Ucs(ucs) => read_ucs(context, ucs, ch, offset, length),
            Self::Ascii => read_ascii(context, ch, offset, length),
            Self::Java(reader) => {
                let JavaReader { decoder, buffered } = &mut **reader;
                match buffered {
                    Some(buffered) => buffered.read(decoder, context, ch, offset, length),
                    None => decoder.read(context, ch, offset, length),
                }
            }
            Self::Text { text, position } => Ok(read_chars(text, position, ch, offset, length)),
        }
    }
}

/// `StringReader.read`: as many characters as asked while they last.
fn read_chars(
    chars: &[u16],
    position: &mut usize,
    ch: &mut [u16],
    offset: usize,
    length: usize,
) -> i32 {
    if length == 0 {
        return 0;
    }
    if *position >= chars.len() {
        return -1;
    }
    let count = length.min(chars.len() - *position);
    ch[offset..offset + count].copy_from_slice(&chars[*position..*position + count]);
    *position += count;
    count as i32
}

fn malformed(what: &str) -> Error {
    Error::Malformed(what.to_owned())
}

/// `UTF8Reader.read(char[], int, int)`.
#[allow(
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "one Java method, kept whole so its byte handling can be compared"
)]
fn read_utf8(
    context: &mut ReadContext<'_, '_>,
    buffer: &mut [u8],
    kept: &mut usize,
    ch: &mut [u16],
    offset: usize,
    length: usize,
) -> Result<i32, Error> {
    let mut out = offset;
    let mut count: i64;
    if *kept == 0 {
        let length = length.min(buffer.len());
        match context.read(buffer, length)? {
            None => return Ok(-1),
            Some(read) => count = read as i64,
        }
    } else {
        count = *kept as i64;
        *kept = 0;
    }
    let total = count.max(0) as usize;
    let mut index = 0;
    while index < total {
        let byte = buffer[index];
        if byte >= 0x80 {
            break;
        }
        ch[out] = u16::from(byte);
        out += 1;
        index += 1;
    }
    // A byte past what was read: the next one from the stream.
    macro_rules! next {
        ($held:expr, $at:literal, $of:literal) => {{
            index += 1;
            if index < total {
                i32::from(buffer[index])
            } else {
                let byte = context.read_byte()?;
                if byte == -1 {
                    if out > offset {
                        for (slot, value) in $held.iter().enumerate() {
                            buffer[slot] = *value as u8;
                        }
                        *kept = $held.len();
                        return Ok((out - offset) as i32);
                    }
                    return Err(malformed(concat!("ExpectedByte ", $at, " of ", $of)));
                }
                count += 1;
                byte
            }
        }};
    }
    macro_rules! keep_or_fail {
        ($held:expr, $what:literal) => {{
            if out > offset {
                for (slot, value) in $held.iter().enumerate() {
                    buffer[slot] = *value as u8;
                }
                *kept = $held.len();
                return Ok((out - offset) as i32);
            }
            return Err(malformed($what));
        }};
    }
    while index < total {
        let byte = buffer[index];
        if byte < 0x80 {
            ch[out] = u16::from(byte);
            out += 1;
            index += 1;
            continue;
        }
        let b0 = i32::from(byte);
        if (b0 & 0xE0) == 0xC0 && (b0 & 0x1E) != 0 {
            let b1 = next!([b0], "2", "2");
            if (b1 & 0xC0) != 0x80 {
                keep_or_fail!([b0, b1], "InvalidByte 2 of 2");
            }
            ch[out] = (((b0 << 6) & 0x07C0) | (b1 & 0x003F)) as u16;
            out += 1;
            count -= 1;
            index += 1;
            continue;
        }
        if (b0 & 0xF0) == 0xE0 {
            let b1 = next!([b0], "2", "3");
            if (b1 & 0xC0) != 0x80
                || (b0 == 0xED && b1 >= 0xA0)
                || (b0.trailing_zeros() >= 4 && (b1 & 0x20) == 0)
            {
                keep_or_fail!([b0, b1], "InvalidByte 2 of 3");
            }
            let b2 = next!([b0, b1], "3", "3");
            if (b2 & 0xC0) != 0x80 {
                keep_or_fail!([b0, b1, b2], "InvalidByte 3 of 3");
            }
            ch[out] = (((b0 << 12) & 0xF000) | ((b1 << 6) & 0x0FC0) | (b2 & 0x003F)) as u16;
            out += 1;
            count -= 2;
            index += 1;
            continue;
        }
        if (b0 & 0xF8) == 0xF0 {
            let b1 = next!([b0], "2", "4");
            if (b1 & 0xC0) != 0x80 || ((b1 & 0x30) == 0 && b0.trailing_zeros() >= 3) {
                keep_or_fail!([b0, b1], "InvalidByte 2 of 4");
            }
            let b2 = next!([b0, b1], "3", "4");
            if (b2 & 0xC0) != 0x80 {
                keep_or_fail!([b0, b1, b2], "InvalidByte 3 of 4");
            }
            let b3 = next!([b0, b1, b2], "4", "4");
            if (b3 & 0xC0) != 0x80 {
                keep_or_fail!([b0, b1, b2, b3], "InvalidByte 4 of 4");
            }
            if out + 1 >= ch.len() {
                for (slot, value) in [b0, b1, b2, b3].iter().enumerate() {
                    buffer[slot] = *value as u8;
                }
                *kept = 4;
                return Ok((out - offset) as i32);
            }
            let uuuuu = ((b0 << 2) & 0x001C) | ((b1 >> 4) & 0x0003);
            if uuuuu > 0x10 {
                return Err(malformed("InvalidHighSurrogate"));
            }
            let wwww = uuuuu - 1;
            let zzzz = b1 & 0x000F;
            let yyyyyy = b2 & 0x003F;
            let xxxxxx = b3 & 0x003F;
            let high = 0xD800 | ((wwww << 6) & 0x03C0) | (zzzz << 2) | (yyyyyy >> 4);
            let low = 0xDC00 | ((yyyyyy << 6) & 0x03C0) | xxxxxx;
            ch[out] = high as u16;
            ch[out + 1] = low as u16;
            out += 2;
            count -= 2;
            index += 1;
            continue;
        }
        keep_or_fail!([b0], "InvalidByte 1 of 1");
    }
    Ok(count as i32)
}

/// `UTF16Reader.read(char[], int, int)`.
fn read_utf16(
    context: &mut ReadContext<'_, '_>,
    big_endian: bool,
    ch: &mut [u16],
    offset: usize,
    length: usize,
) -> Result<i32, Error> {
    let mut buffer = [0_u8; BUFFER_SIZE];
    let byte_length = (length << 1).min(BUFFER_SIZE);
    let Some(mut byte_count) = context.read(&mut buffer, byte_length)? else {
        return Ok(-1);
    };
    if byte_count & 1 != 0 {
        let byte = context.read_byte()?;
        if byte == -1 {
            return Err(malformed("ExpectedByte 2 of 2"));
        }
        // `fBuffer[byteCount++]`: past the buffer when it was full.
        if byte_count >= BUFFER_SIZE {
            return Err(Error::Runtime("ArrayIndexOutOfBoundsException".into()));
        }
        buffer[byte_count] = byte as u8;
        byte_count += 1;
    }
    let char_count = byte_count >> 1;
    for (slot, pair) in buffer[..char_count * 2].chunks(2).enumerate() {
        ch[offset + slot] = if big_endian {
            u16::from_be_bytes([pair[0], pair[1]])
        } else {
            u16::from_le_bytes([pair[0], pair[1]])
        };
    }
    Ok(char_count as i32)
}

/// `UCSReader.read(char[], int, int)`.
fn read_ucs(
    context: &mut ReadContext<'_, '_>,
    ucs: &mut Ucs,
    ch: &mut [u16],
    offset: usize,
    length: usize,
) -> Result<i32, Error> {
    let Ucs {
        four,
        big_endian,
        buffer,
        written,
    } = ucs;
    let shift = if *four { 2 } else { 1 };
    let byte_length = (length << shift).min(buffer.len());
    let Some(mut count) = context.read(buffer, byte_length)? else {
        return Ok(-1);
    };
    *written = (*written).max(count);
    let store = |buffer: &mut [u8], written: &mut usize, index: usize, byte: u8| {
        let slot = buffer.get_mut(index).ok_or_else(|| {
            Error::Runtime(format!(
                "ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {BUFFER_SIZE}"
            ))
        })?;
        *slot = byte;
        *written = (*written).max(index + 1);
        Ok::<(), Error>(())
    };
    if *four {
        let missing = (4 - (count & 3)) & 3;
        for i in 0..missing {
            let byte = context.read_byte()?;
            if byte == -1 {
                // The rest is padded with zeros.
                for j in i..missing {
                    store(buffer, written, count + j, 0)?;
                }
                break;
            }
            store(buffer, written, count + i, byte as u8)?;
        }
        count += missing;
    } else if count & 1 != 0 {
        // An odd count takes one more byte. At the end there is none: the
        // last unit pairs the odd byte with what the buffer holds after it,
        // and a zero lands one further on. A byte this reader never wrote
        // there is an earlier parse's (the thread's recycled buffer; a
        // `StAX` reader's own buffer counts as written, all zeros), so the
        // outcome is refused (spec-jdk-xml.md §3.4, §4; written clean-room).
        let byte = context.read_byte()?;
        if byte == -1 {
            if count >= *written {
                return Err(Error::Undecidable(
                    crate::tika::Undecidable::JvmHistory,
                    "a UCS-2 odd last byte pairs with a byte an earlier parse left in the \
                     recycled buffer"
                        .into(),
                ));
            }
            store(buffer, written, count + 1, 0)?;
        } else {
            store(buffer, written, count, byte as u8)?;
        }
        count += 1;
    }
    let chars = count >> shift;
    for i in 0..chars {
        let unit = if *four {
            let b = &buffer[i * 4..i * 4 + 4];
            if *big_endian {
                u32::from_be_bytes([b[0], b[1], b[2], b[3]])
            } else {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            }
        } else {
            let b = &buffer[i * 2..i * 2 + 2];
            if *big_endian {
                u32::from(u16::from_be_bytes([b[0], b[1]]))
            } else {
                u32::from(u16::from_le_bytes([b[0], b[1]]))
            }
        };
        // `(char)`: the low sixteen bits.
        ch[offset + i] = unit as u16;
    }
    Ok(chars as i32)
}

/// `ASCIIReader.read(char[], int, int)`.
fn read_ascii(
    context: &mut ReadContext<'_, '_>,
    ch: &mut [u16],
    offset: usize,
    length: usize,
) -> Result<i32, Error> {
    let mut buffer = [0_u8; BUFFER_SIZE];
    let length = length.min(BUFFER_SIZE);
    let Some(count) = context.read(&mut buffer, length)? else {
        return Ok(-1);
    };
    for (i, byte) in buffer[..count].iter().enumerate() {
        if *byte >= 0x80 {
            return Err(malformed("InvalidASCII"));
        }
        ch[offset + i] = u16::from(*byte);
    }
    Ok(count as i32)
}
