//! The `javax.imageio.stream.ImageInputStream` `DCTFilter` creates over
//! the encoded bytes (`ImageIO.createImageInputStream`), with the
//! behaviour the JPEG reader and `DCTFilter` observe.
//!
//! Written clean-room from `docs/clean-room/spec-java-imageio-jpeg.md`
//! §2.2, the Java SE 21 `ImageInputStream`/`ImageInputStreamImpl`
//! Javadoc and black-box probes (`tests/fixtures/clean-room/
//! wp15-imageio-jpeg/`); no JDK or prior-port source consulted.
//!
//! The whole input is in memory and nothing is ever flushed, so the
//! flushed position stays 0: a seek may go anywhere at or after it,
//! including past the end, and reads there find no data.

use super::Thrown;

/// An `ImageInputStream` over a byte slice.
#[derive(Debug)]
pub(super) struct ImageStream<'a> {
    /// The bytes.
    data: &'a [u8],
    /// `streamPos`.
    position: u64,
    /// The `mark()` stack.
    marks: Vec<u64>,
}

impl<'a> ImageStream<'a> {
    /// A stream at position 0.
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            marks: Vec::new(),
        }
    }

    /// `getStreamPosition`.
    pub(super) fn position(&self) -> u64 {
        self.position
    }

    /// The bytes from `position` on (empty past the end).
    fn rest(&self) -> &'a [u8] {
        let start = usize::try_from(self.position)
            .unwrap_or(usize::MAX)
            .min(self.data.len());
        &self.data[start..]
    }

    /// `seek`: any position from the flushed one (0) on.
    pub(super) fn seek(&mut self, position: i64) -> Result<(), Thrown> {
        if position < 0 {
            return Err(Thrown::Runtime(
                "java.lang.IndexOutOfBoundsException: pos < flushedPos!".to_owned(),
            ));
        }
        self.position = position as u64;
        Ok(())
    }

    /// Moves to `position`, which is never before the flushed one.
    pub(super) fn set_position(&mut self, position: u64) {
        self.position = position;
    }

    /// `read()`: a byte, or -1 at or past the end.
    pub(super) fn read_byte(&mut self) -> i32 {
        match self.rest().first() {
            Some(&byte) => {
                self.position += 1;
                i32::from(byte)
            }
            None => -1,
        }
    }

    /// `read(buffer, 0, buffer.length)`: the count read, 0 for an empty
    /// buffer, -1 at or past the end.
    pub(super) fn read_into(&mut self, buffer: &mut [u8]) -> i32 {
        if buffer.is_empty() {
            return 0;
        }
        let rest = self.rest();
        if rest.is_empty() {
            return -1;
        }
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.position += count as u64;
        count as i32
    }

    /// `skipBytes(n)`: moves by `n`, even past the end, and reports `n`.
    pub(super) fn skip_bytes(&mut self, count: i64) -> Result<i64, Thrown> {
        self.seek(self.position as i64 + count)?;
        Ok(count)
    }

    /// `readUnsignedShort`: `EOFException` when the two bytes are not
    /// there (the byte that is, is consumed).
    pub(super) fn read_unsigned_short(&mut self) -> Result<u16, Thrown> {
        let high = self.read_byte();
        let low = self.read_byte();
        if high < 0 || low < 0 {
            return Err(Thrown::Io(None));
        }
        Ok(((high << 8) | low) as u16)
    }

    /// `mark()`.
    pub(super) fn mark(&mut self) {
        self.marks.push(self.position);
    }

    /// `reset()`: back to the last mark, if any.
    pub(super) fn reset(&mut self) {
        if let Some(position) = self.marks.pop() {
            self.position = position;
        }
    }
}
