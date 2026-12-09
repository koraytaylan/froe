//! The `java.io` reading path Xerces takes for every charset it has no
//! reader of its own for: `InputStreamReader`'s `sun.nio.cs.StreamDecoder`
//! (and the `BufferedReader` `XMLEntityManager.createReader` wraps it in),
//! over a JDK `CharsetDecoder` set to `CodingErrorAction.REPLACE`.
//!
//! The decoders themselves are the JDK charsets' `decodeLoop`s, behind
//! [`JavaDecoder`]; [`jdk_decoder`] is where froe finds the one a charset
//! name resolves to. How many bytes each `StreamDecoder` read asks the
//! stream for and how many characters it hands back decide where Xerces
//! splits character data and where it reports an error, so the reading
//! half (`StreamDecoder.read`, `implRead`, `readBytes`, `read0` and
//! `CharsetDecoder.decode`'s REPLACE handling) is ported to the byte.

use super::{Error, Result};
use crate::tika::JavaCharsets;

/// What a `decodeLoop` (and `CharsetDecoder.decode`) returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoderResult {
    /// `UNDERFLOW`: the input ran out (perhaps mid-sequence).
    Underflow,
    /// `OVERFLOW`: the output is full.
    Overflow,
    /// `malformedForLength(n)`.
    Malformed(usize),
    /// `unmappableForLength(n)`: constructed by the multi-byte decoders
    /// that plug in through [`jdk_decoder`].
    #[cfg_attr(not(test), allow(dead_code))]
    Unmappable(usize),
}

/// A JDK `CharsetDecoder`'s own half: `decodeLoop` and `implReset`.
pub(crate) trait JavaDecoder {
    /// `decodeLoop(src, dst)` over `src[*read..]` and `dst[*written..]`
    /// (both slices end at the buffers' limits), advancing `read` and
    /// `written` past what it consumed and produced.
    fn decode_loop(
        &mut self,
        src: &[u8],
        read: &mut usize,
        dst: &mut [u16],
        written: &mut usize,
    ) -> CoderResult;

    /// `implReset()`.
    fn reset(&mut self) {}
}

/// The decoder `new InputStreamReader(in, name)` builds: the JDK charset
/// `charset` (a canonical name; `single_byte` as `jdk_charsets` records
/// it) with malformed and unmappable input replaced.
///
/// froe has the single-byte charsets through [`JavaCharsets`] (their
/// decoders keep no state, so each byte's character is the whole
/// decoder); the others come with froe's port of the JDK charsets.
///
/// # Errors
///
/// [`Error::Unsupported`] for a charset froe does not have.
pub(super) fn jdk_decoder(
    charset: &str,
    single_byte: bool,
    charsets: &dyn JavaCharsets,
) -> Result<Box<dyn JavaDecoder>> {
    #[cfg(test)]
    if let Some(decoder) = tests::decoder(charset) {
        return Ok(decoder);
    }
    if single_byte {
        return Ok(Box::new(ByteTable::new(charsets, charset)?));
    }
    Err(Error::Unsupported(format!(
        "a document in the multi-byte JDK charset {charset}"
    )))
}

/// `CharsetDecoder.replacement()`.
const REPLACEMENT: u16 = 0xFFFD;

/// `CharsetDecoder.decode(in, out, endOfInput)` with both actions
/// `REPLACE`: errors become `U+FFFD` and the bad bytes are skipped.
pub(crate) fn decode(
    decoder: &mut dyn JavaDecoder,
    src: &[u8],
    read: &mut usize,
    dst: &mut [u16],
    written: &mut usize,
    end_of_input: bool,
) -> CoderResult {
    loop {
        let result = match decoder.decode_loop(src, read, dst, written) {
            CoderResult::Overflow => return CoderResult::Overflow,
            CoderResult::Underflow if end_of_input && *read < src.len() => {
                CoderResult::Malformed(src.len() - *read)
            }
            CoderResult::Underflow => return CoderResult::Underflow,
            error => error,
        };
        let (CoderResult::Malformed(length) | CoderResult::Unmappable(length)) = result else {
            return result;
        };
        if *written >= dst.len() {
            return CoderResult::Overflow;
        }
        dst[*written] = REPLACEMENT;
        *written += 1;
        *read += length;
    }
}

/// The byte stream under a `StreamDecoder`: Xerces' rewindable stream with
/// the current entity's chunk flags.
pub(super) trait ByteSource {
    /// `in.read(buf, 0, buf.length)`: `None` at the end.
    ///
    /// # Errors
    ///
    /// What the stream throws.
    fn read_bytes(&mut self, buf: &mut [u8]) -> Result<Option<usize>>;

    /// `in.available()`.
    fn available(&mut self) -> i64;
}

/// `StreamDecoder.DEFAULT_BYTE_BUFFER_SIZE`.
const BYTE_BUFFER_SIZE: usize = 8192;

/// `sun.nio.cs.StreamDecoder` over an `InputStream`.
pub(super) struct StreamDecoder {
    decoder: Box<dyn JavaDecoder>,
    /// `bb`, between its `position` and `limit` (flipped for reading).
    bytes: Box<[u8]>,
    position: usize,
    limit: usize,
    /// `leftoverChar`, when `haveLeftoverChar`.
    leftover: Option<u16>,
}

impl StreamDecoder {
    /// `StreamDecoder(in, lock, decoder)`: an empty byte buffer.
    pub(super) fn new(decoder: Box<dyn JavaDecoder>) -> Self {
        Self {
            decoder,
            bytes: vec![0; BYTE_BUFFER_SIZE].into_boxed_slice(),
            position: 0,
            limit: 0,
            leftover: None,
        }
    }

    /// `read(cbuf, offset, length)` (`lockedRead`).
    ///
    /// # Errors
    ///
    /// What the stream throws.
    pub(super) fn read(
        &mut self,
        input: &mut dyn ByteSource,
        cbuf: &mut [u16],
        offset: usize,
        length: usize,
    ) -> Result<i32> {
        if length == 0 {
            return Ok(0);
        }
        let mut off = offset;
        let mut len = length;
        let mut n = 0;
        if let Some(leftover) = self.leftover.take() {
            cbuf[off] = leftover;
            off += 1;
            len -= 1;
            n = 1;
            if len == 0 || !self.impl_ready(input) {
                return Ok(n);
            }
        }
        if len == 1 {
            let c = self.read0(input)?;
            if c == -1 {
                return Ok(if n == 0 { -1 } else { n });
            }
            cbuf[off] = c as u16;
            return Ok(n + 1);
        }
        let read = self.impl_read(input, cbuf, off, off + len)?;
        Ok(if read < 0 {
            if n == 1 { 1 } else { read }
        } else {
            n + read
        })
    }

    /// `ready()` (`lockedReady`).
    pub(super) fn ready(&self, input: &mut dyn ByteSource) -> bool {
        self.leftover.is_some() || self.impl_ready(input)
    }

    /// `read0()`: two characters decoded, one kept back.
    fn read0(&mut self, input: &mut dyn ByteSource) -> Result<i32> {
        if let Some(leftover) = self.leftover.take() {
            return Ok(i32::from(leftover));
        }
        let mut cb = [0_u16; 2];
        match self.read(input, &mut cb, 0, 2)? {
            -1 => Ok(-1),
            2 => {
                self.leftover = Some(cb[1]);
                Ok(i32::from(cb[0]))
            }
            1 => Ok(i32::from(cb[0])),
            other => Err(Error::Runtime(format!(
                "AssertionError: StreamDecoder.read0 read {other}"
            ))),
        }
    }

    /// `readBytes()`: compacts the buffer and fills it from the stream once.
    fn read_bytes(&mut self, input: &mut dyn ByteSource) -> Result<i32> {
        self.bytes.copy_within(self.position..self.limit, 0);
        let start = self.limit - self.position;
        let read = input.read_bytes(&mut self.bytes[start..]);
        // `finally { bb.flip(); }`
        let end = match read {
            Ok(Some(count)) if count > 0 => start + count,
            _ => start,
        };
        self.position = 0;
        self.limit = end;
        match read? {
            None => Ok(-1),
            Some(0) => Err(Error::Runtime(
                "IOException: Underlying input stream returned zero bytes".into(),
            )),
            Some(_) => Ok(self.limit as i32),
        }
    }

    /// `implRead(cbuf, off, end)`.
    fn impl_read(
        &mut self,
        input: &mut dyn ByteSource,
        cbuf: &mut [u16],
        off: usize,
        end: usize,
    ) -> Result<i32> {
        let dst = &mut cbuf[off..end];
        let mut written = 0;
        let mut eof = false;
        loop {
            let result = decode(
                &mut *self.decoder,
                &self.bytes[..self.limit],
                &mut self.position,
                dst,
                &mut written,
                eof,
            );
            if result != CoderResult::Underflow {
                // `OVERFLOW` (REPLACE reports nothing else).
                break;
            }
            if eof || written == dst.len() {
                break;
            }
            if written > 0 && !in_ready(input) {
                // Block at most once.
                break;
            }
            if self.read_bytes(input)? < 0 {
                eof = true;
                if written == 0 && self.position >= self.limit {
                    break;
                }
            }
        }
        if eof {
            self.decoder.reset();
        }
        if written == 0 && eof {
            return Ok(-1);
        }
        Ok(written as i32)
    }

    /// `implReady()`.
    fn impl_ready(&self, input: &mut dyn ByteSource) -> bool {
        self.position < self.limit || in_ready(input)
    }
}

/// `StreamDecoder.inReady()`.
fn in_ready(input: &mut dyn ByteSource) -> bool {
    input.available() > 0
}

/// `BufferedReader.DEFAULT_CHAR_BUFFER_SIZE`.
const CHAR_BUFFER_SIZE: usize = 8192;

/// `java.io.BufferedReader` (never marked, never skipping a line feed)
/// over a `StreamDecoder`.
pub(super) struct BufferedReader {
    cb: Box<[u16]>,
    chars: usize,
    next: usize,
}

impl BufferedReader {
    /// `new BufferedReader(in)`.
    pub(super) fn new() -> Self {
        Self {
            cb: vec![0; CHAR_BUFFER_SIZE].into_boxed_slice(),
            chars: 0,
            next: 0,
        }
    }

    /// `read(cbuf, off, len)` (`implRead`).
    ///
    /// # Errors
    ///
    /// What the stream throws.
    pub(super) fn read(
        &mut self,
        inner: &mut StreamDecoder,
        input: &mut dyn ByteSource,
        cbuf: &mut [u16],
        off: usize,
        len: usize,
    ) -> Result<i32> {
        if len == 0 {
            return Ok(0);
        }
        let n = self.read1(inner, input, cbuf, off, len)?;
        if n <= 0 {
            return Ok(n);
        }
        let mut n = n as usize;
        while n < len && inner.ready(input) {
            let n1 = self.read1(inner, input, cbuf, off + n, len - n)?;
            if n1 <= 0 {
                break;
            }
            n += n1 as usize;
        }
        Ok(n as i32)
    }

    /// `read1(cbuf, off, len)`.
    fn read1(
        &mut self,
        inner: &mut StreamDecoder,
        input: &mut dyn ByteSource,
        cbuf: &mut [u16],
        off: usize,
        len: usize,
    ) -> Result<i32> {
        if self.next >= self.chars {
            if len >= self.cb.len() {
                return inner.read(input, cbuf, off, len);
            }
            self.fill(inner, input)?;
        }
        if self.next >= self.chars {
            return Ok(-1);
        }
        let n = len.min(self.chars - self.next);
        cbuf[off..off + n].copy_from_slice(&self.cb[self.next..self.next + n]);
        self.next += n;
        Ok(n as i32)
    }

    /// `fill()`, unmarked.
    fn fill(&mut self, inner: &mut StreamDecoder, input: &mut dyn ByteSource) -> Result<()> {
        let length = self.cb.len();
        let n = loop {
            let n = inner.read(input, &mut self.cb, 0, length)?;
            if n != 0 {
                break n;
            }
        };
        if n > 0 {
            self.chars = n as usize;
            self.next = 0;
        }
        Ok(())
    }
}

/// A single-byte JDK charset's decoder (`sun.nio.cs.SingleByte.Decoder`):
/// each byte's character, `U+FFFD` for the unmappable ones (which REPLACE
/// turns into the same `U+FFFD`, one character for one byte).
struct ByteTable {
    table: Box<[u16; 256]>,
}

impl ByteTable {
    /// Each byte's character, as [`JavaCharsets`] decodes it.
    fn new(charsets: &dyn JavaCharsets, charset: &str) -> Result<Self> {
        let mut table = Box::new([0_u16; 256]);
        for (byte, slot) in table.iter_mut().enumerate() {
            let decoded = charsets.decode(charset, &[byte as u8]).ok_or_else(|| {
                Error::Unsupported(format!(
                    "the JDK charset {charset} is not available to froe"
                ))
            })?;
            let [unit] = decoded[..] else {
                return Err(Error::Unsupported(format!(
                    "the JDK charset {charset} does not decode one byte to one character"
                )));
            };
            *slot = unit;
        }
        Ok(Self { table })
    }
}

impl JavaDecoder for ByteTable {
    fn decode_loop(
        &mut self,
        src: &[u8],
        read: &mut usize,
        dst: &mut [u16],
        written: &mut usize,
    ) -> CoderResult {
        while *read < src.len() && *written < dst.len() {
            dst[*written] = self.table[usize::from(src[*read])];
            *read += 1;
            *written += 1;
        }
        if *read < src.len() {
            CoderResult::Overflow
        } else {
            CoderResult::Underflow
        }
    }
}

#[cfg(test)]
#[path = "decoder_tests.rs"]
pub(crate) mod tests;
