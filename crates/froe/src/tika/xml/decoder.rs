//! The `java.io` reading path Xerces takes for every charset it has no
//! reader of its own for: `InputStreamReader`'s `sun.nio.cs.StreamDecoder`
//! (and the `BufferedReader` `XMLEntityManager.createReader` wraps it in),
//! over a JDK `CharsetDecoder` set to `CodingErrorAction.REPLACE`.
//!
//! The decoder is `crate::java_charset`'s `CharsetDecoder` for the charset
//! the name resolves to ([`jdk_decoder`]), every charset of the image's
//! JDK. How many bytes each `StreamDecoder` read asks the stream for and
//! how many characters it hands back decide where Xerces splits character
//! data and where it reports an error, so the reading half
//! (`StreamDecoder.read`, `implRead`, `readBytes` and `read0`) is ported
//! here to the byte, over Xerces' own stream.

use super::{Error, Result};
use crate::java_charset::{ByteBuf, CharBuf, Charset, CharsetDecoder, CoderResult};

/// The decoder `new InputStreamReader(in, name)` builds: the JDK charset
/// `charset` (a canonical name) with malformed and unmappable input
/// replaced.
///
/// # Errors
///
/// [`Error::Runtime`] (`UnsupportedEncodingException`) for a name no
/// charset of the image has.
pub(super) fn jdk_decoder(charset: &str) -> Result<CharsetDecoder> {
    Charset::for_name(charset)
        .map(Charset::new_decoder)
        .ok_or_else(|| Error::Runtime(format!("UnsupportedEncodingException: {charset}")))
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
    decoder: CharsetDecoder,
    /// `bb`, between its `position` and `limit` (flipped for reading).
    bytes: Box<[u8]>,
    position: usize,
    limit: usize,
    /// `leftoverChar`, when `haveLeftoverChar`.
    leftover: Option<u16>,
}

impl StreamDecoder {
    /// `StreamDecoder(in, lock, decoder)`: an empty byte buffer.
    pub(super) fn new(decoder: CharsetDecoder) -> Self {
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
        let mut dst = CharBuf {
            array: &mut cbuf[off..end],
            position: 0,
            limit: end - off,
        };
        let mut eof = false;
        loop {
            let mut src = ByteBuf {
                array: &self.bytes[..],
                position: self.position,
                limit: self.limit,
            };
            let result = self.decoder.decode(&mut src, &mut dst, eof);
            self.position = src.position;
            let written = dst.position;
            if result != CoderResult::Underflow {
                // `OVERFLOW` (REPLACE reports nothing else).
                break;
            }
            if eof || written == dst.limit {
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
        if dst.position == 0 && eof {
            return Ok(-1);
        }
        Ok(dst.position as i32)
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

#[cfg(test)]
#[path = "decoder_tests.rs"]
pub(crate) mod tests;
