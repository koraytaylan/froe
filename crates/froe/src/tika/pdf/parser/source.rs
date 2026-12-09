//! `PDFBox`'s `SequentialSource`s: [`RandomAccessSource`] over the whole
//! file (`ScratchFileBuffer` as `PDDocument.load(InputStream)` builds it)
//! and [`InputStreamSource`] over a decoded stream (a `PushbackInputStream`
//! of 32767 bytes over the stream, or over the `SequenceInputStream` of a
//! page's content streams).
//!
//! Both answer `-1` at the end as Java's `read()` does; their quirks are
//! kept: `RandomAccessSource.unread` rewinds one byte whatever it is given,
//! `InputStreamSource.unread(-1)` pushes back `0xFF`, and
//! `InputStreamSource.read()` counts a position even at the end.

use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The `SequentialSource` interface `BaseParser` reads through.
pub(crate) trait SequentialSource {
    /// `read()`: the next byte, or `-1` at the end.
    fn read(&mut self) -> PdfResult<i32>;
    /// `read(byte[], offset, length)`: the count read, or `-1`.
    fn read_into(&mut self, buffer: &mut [u8], offset: usize, length: usize) -> PdfResult<i32>;
    /// `getPosition()`.
    fn position(&self) -> i64;
    /// `peek()`: the next byte without consuming it, or `-1`.
    fn peek(&mut self) -> PdfResult<i32>;
    /// `unread(int)`.
    fn unread(&mut self, byte: i32) -> PdfResult<()>;
    /// `unread(byte[])` (and `unread(byte[], 0, length)`).
    fn unread_bytes(&mut self, bytes: &[u8]) -> PdfResult<()>;
    /// `isEOF()`.
    fn is_eof(&mut self) -> PdfResult<bool>;
    /// `close()`.
    fn close(&mut self);
    /// `isClosed()`.
    fn is_closed(&self) -> bool;

    /// `readFully(length)`: exactly `length` bytes, or an `EOFException`.
    fn read_fully(&mut self, length: usize) -> PdfResult<Vec<u8>> {
        let mut bytes = vec![0; length];
        let mut read = 0;
        loop {
            let count = self.read_into(&mut bytes, read, length - read)?;
            if count < 0 {
                return Err(PdfError::Io("java.io.EOFException".into()));
            }
            read += count as usize;
            if read >= length {
                return Ok(bytes);
            }
        }
    }
}

/// `RandomAccessSource` over `ScratchFileBuffer`: seeking past the end is
/// an `EOFException`, before the start an `IOException`.
#[derive(Debug)]
pub(crate) struct RandomAccessSource<'a> {
    /// The whole file.
    data: &'a [u8],
    /// The current position.
    position: usize,
}

impl<'a> RandomAccessSource<'a> {
    /// A source at position 0.
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// `length()`.
    pub(crate) fn length(&self) -> i64 {
        self.data.len() as i64
    }

    /// `seek(position)`.
    pub(crate) fn seek(&mut self, position: i64) -> PdfResult<()> {
        if position > self.length() {
            return Err(PdfError::Io("java.io.EOFException".into()));
        }
        if position < 0 {
            return Err(PdfError::Io(format!("Negative seek offset: {position}")));
        }
        self.position = position as usize;
        Ok(())
    }

    /// `rewind(bytes)`.
    pub(crate) fn rewind(&mut self, bytes: usize) -> PdfResult<()> {
        self.seek(self.position as i64 - bytes as i64)
    }

    /// The bytes from `start` to `end`, clamped to the file.
    pub(crate) fn slice(&self, start: usize, end: usize) -> &'a [u8] {
        let end = end.min(self.data.len());
        &self.data[start.min(end)..end]
    }
}

impl SequentialSource for RandomAccessSource<'_> {
    fn read(&mut self) -> PdfResult<i32> {
        Ok(match self.data.get(self.position) {
            Some(&byte) => {
                self.position += 1;
                i32::from(byte)
            }
            None => -1,
        })
    }

    fn read_into(&mut self, buffer: &mut [u8], offset: usize, length: usize) -> PdfResult<i32> {
        if self.position >= self.data.len() {
            return Ok(-1);
        }
        let count = length.min(self.data.len() - self.position);
        buffer[offset..offset + count]
            .copy_from_slice(&self.data[self.position..self.position + count]);
        self.position += count;
        Ok(count as i32)
    }

    fn position(&self) -> i64 {
        self.position as i64
    }

    fn peek(&mut self) -> PdfResult<i32> {
        Ok(self
            .data
            .get(self.position)
            .map_or(-1, |&byte| i32::from(byte)))
    }

    fn unread(&mut self, _byte: i32) -> PdfResult<()> {
        self.rewind(1)
    }

    fn unread_bytes(&mut self, bytes: &[u8]) -> PdfResult<()> {
        self.rewind(bytes.len())
    }

    fn is_eof(&mut self) -> PdfResult<bool> {
        Ok(self.position >= self.data.len())
    }

    fn close(&mut self) {}

    fn is_closed(&self) -> bool {
        false
    }
}

/// The capacity of `InputStreamSource`'s `PushbackInputStream`.
const PUSHBACK_CAPACITY: usize = 32767;

/// `InputStreamSource` over a `PushbackInputStream(input, 32767)`. The
/// input is a sequence of segments read as `SequenceInputStream` reads
/// them: a bulk read never crosses from one segment into the next.
#[derive(Debug)]
pub(crate) struct InputStreamSource<'a> {
    /// The underlying stream's segments.
    segments: Vec<&'a [u8]>,
    /// The segment being read.
    segment: usize,
    /// The position within that segment.
    offset: usize,
    /// The pushed-back bytes, the next one to read last.
    pushback: Vec<u8>,
    /// `InputStreamSource.position` (a Java `int`).
    position: i32,
    /// Whether `close()` was called.
    closed: bool,
}

impl<'a> InputStreamSource<'a> {
    /// A source over the concatenation of `segments`.
    pub(crate) fn new(segments: Vec<&'a [u8]>) -> Self {
        Self {
            segments,
            segment: 0,
            offset: 0,
            pushback: Vec::new(),
            position: 0,
            closed: false,
        }
    }

    /// `PushbackInputStream.ensureOpen`.
    fn ensure_open(&self) -> PdfResult<()> {
        if self.closed {
            return Err(PdfError::Io("Stream closed".into()));
        }
        Ok(())
    }

    /// `SequenceInputStream.read()`.
    fn underlying_read(&mut self) -> i32 {
        while let Some(segment) = self.segments.get(self.segment) {
            if let Some(&byte) = segment.get(self.offset) {
                self.offset += 1;
                return i32::from(byte);
            }
            self.segment += 1;
            self.offset = 0;
        }
        -1
    }

    /// `SequenceInputStream.read(b, off, len)` with `len > 0`.
    fn underlying_read_into(&mut self, buffer: &mut [u8], offset: usize, length: usize) -> i32 {
        while let Some(segment) = self.segments.get(self.segment) {
            if self.offset < segment.len() {
                let count = length.min(segment.len() - self.offset);
                buffer[offset..offset + count]
                    .copy_from_slice(&segment[self.offset..self.offset + count]);
                self.offset += count;
                return count as i32;
            }
            self.segment += 1;
            self.offset = 0;
        }
        -1
    }

    /// `PushbackInputStream.read()`.
    fn pushback_read(&mut self) -> PdfResult<i32> {
        self.ensure_open()?;
        Ok(match self.pushback.pop() {
            Some(byte) => i32::from(byte),
            None => self.underlying_read(),
        })
    }

    /// `PushbackInputStream.unread(int)`.
    fn pushback_unread(&mut self, byte: i32) -> PdfResult<()> {
        self.ensure_open()?;
        if self.pushback.len() >= PUSHBACK_CAPACITY {
            return Err(PdfError::Io("Push back buffer is full".into()));
        }
        self.pushback.push(byte as u8);
        Ok(())
    }

    /// `PushbackInputStream.read(b, off, len)`.
    fn pushback_read_into(
        &mut self,
        buffer: &mut [u8],
        mut offset: usize,
        mut length: usize,
    ) -> PdfResult<i32> {
        self.ensure_open()?;
        if length == 0 {
            return Ok(0);
        }
        let available = self.pushback.len().min(length);
        for slot in &mut buffer[offset..offset + available] {
            *slot = self.pushback.pop().unwrap_or_default();
        }
        offset += available;
        length -= available;
        if length > 0 {
            let read = self.underlying_read_into(buffer, offset, length);
            if read == -1 {
                return Ok(if available == 0 { -1 } else { available as i32 });
            }
            return Ok(available as i32 + read);
        }
        Ok(available as i32)
    }
}

impl SequentialSource for InputStreamSource<'_> {
    fn read(&mut self) -> PdfResult<i32> {
        let byte = self.pushback_read()?;
        self.position = self.position.wrapping_add(1);
        Ok(byte)
    }

    fn read_into(&mut self, buffer: &mut [u8], offset: usize, length: usize) -> PdfResult<i32> {
        let count = self.pushback_read_into(buffer, offset, length)?;
        if count > 0 {
            self.position = self.position.wrapping_add(count);
            Ok(count)
        } else {
            Ok(-1)
        }
    }

    fn position(&self) -> i64 {
        i64::from(self.position)
    }

    fn peek(&mut self) -> PdfResult<i32> {
        let byte = self.pushback_read()?;
        if byte != -1 {
            self.pushback_unread(byte)?;
        }
        Ok(byte)
    }

    fn unread(&mut self, byte: i32) -> PdfResult<()> {
        self.pushback_unread(byte)?;
        self.position = self.position.wrapping_sub(1);
        Ok(())
    }

    fn unread_bytes(&mut self, bytes: &[u8]) -> PdfResult<()> {
        self.ensure_open()?;
        if bytes.len() > PUSHBACK_CAPACITY - self.pushback.len() {
            return Err(PdfError::Io("Push back buffer is full".into()));
        }
        self.pushback.extend(bytes.iter().rev());
        self.position = self.position.wrapping_sub(bytes.len() as i32);
        Ok(())
    }

    fn is_eof(&mut self) -> PdfResult<bool> {
        Ok(self.peek()? == -1)
    }

    fn close(&mut self) {
        self.closed = true;
    }

    fn is_closed(&self) -> bool {
        self.closed
    }
}
