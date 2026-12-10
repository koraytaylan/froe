//! The `ImageInputStream` `DCTFilter` reads through:
//! `ImageIO.createImageInputStream` over the encoded bytes (a
//! `FileCacheImageInputStream`, or a `MemoryCacheImageInputStream` once
//! `ImageIO.setUseCache(false)` ran; both read alike).
//!
//! The facts the decoder depends on:
//! - `seek` accepts any position at or after the flushed position (0 here:
//!   nothing flushes), past the end too; below it throws
//!   `IndexOutOfBoundsException("pos < flushedPos!")`.
//! - `skipBytes(n)` is `seek(position + n)` and reports `n`, at the end of
//!   the data or not.
//! - `read(byte[], off, len)` returns what is left up to `len` (`-1` at or
//!   past the end, `0` for `len == 0`), after checking its arguments.

use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `ImageInputStreamImpl.seek`'s refusal of a position below the flushed
/// one.
const BELOW_FLUSHED: &str = "java.lang.IndexOutOfBoundsException: pos < flushedPos!";

/// The stream over the encoded bytes and its position.
#[derive(Debug)]
pub(super) struct Stream<'a> {
    /// The encoded bytes.
    data: &'a [u8],
    /// `streamPos`: may lie past the end after a seek or a skip.
    position: i64,
    /// The positions `mark()` pushed.
    marks: Vec<i64>,
}

impl<'a> Stream<'a> {
    /// A stream at position 0.
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            marks: Vec::new(),
        }
    }

    /// `getStreamPosition()`.
    pub(super) fn position(&self) -> i64 {
        self.position
    }

    /// The bytes from the position to the end (none past the end).
    fn remaining(&self) -> &'a [u8] {
        usize::try_from(self.position)
            .ok()
            .and_then(|start| self.data.get(start..))
            .unwrap_or(&[])
    }

    /// `read()`: the next byte, or `-1` at or past the end.
    pub(super) fn read(&mut self) -> i32 {
        match self.remaining().first() {
            Some(&byte) => {
                self.position += 1;
                i32::from(byte)
            }
            None => -1,
        }
    }

    /// `read(target, offset, length)`: the count copied, `-1` at the end.
    pub(super) fn read_into(
        &mut self,
        target: &mut [u8],
        offset: i32,
        length: i32,
    ) -> PdfResult<i32> {
        let end = i64::from(offset) + i64::from(length);
        if offset < 0 || length < 0 || end > target.len() as i64 {
            return Err(PdfError::Runtime(
                "java.lang.IndexOutOfBoundsException: off < 0 || len < 0 || off+len > b.length || off+len < 0!"
                    .to_owned(),
            ));
        }
        if length == 0 {
            return Ok(0);
        }
        let available = self.remaining();
        let count = available.len().min(length as usize);
        if count == 0 {
            return Ok(-1);
        }
        let start = offset as usize;
        target[start..start + count].copy_from_slice(&available[..count]);
        self.position += count as i64;
        Ok(count as i32)
    }

    /// `read(target, 0, target.length)` as the native source manager calls
    /// it: the count copied, 0 at the end.
    pub(super) fn fill(&mut self, target: &mut [u8]) -> usize {
        let available = self.remaining();
        let count = available.len().min(target.len());
        target[..count].copy_from_slice(&available[..count]);
        self.position += count as i64;
        count
    }

    /// `seek(position)`.
    pub(super) fn seek(&mut self, position: i64) -> PdfResult<()> {
        if position < 0 {
            return Err(PdfError::Runtime(BELOW_FLUSHED.to_owned()));
        }
        self.position = position;
        Ok(())
    }

    /// `skipBytes(count)`: always the whole count (`seek` past the end).
    pub(super) fn skip(&mut self, count: i64) -> PdfResult<i64> {
        let start = self.position;
        self.seek(start.saturating_add(count))?;
        Ok(self.position - start)
    }

    /// `mark()`.
    pub(super) fn mark(&mut self) {
        self.marks.push(self.position);
    }

    /// `reset()`: back to the last mark (no mark: no move).
    pub(super) fn reset(&mut self) {
        if let Some(position) = self.marks.pop() {
            self.position = position;
        }
    }

    /// `readUnsignedShort()`: two bytes, or `EOFException` (no message).
    pub(super) fn read_unsigned_short(&mut self) -> PdfResult<i32> {
        let high = self.read();
        let low = self.read();
        if high < 0 || low < 0 {
            return Err(PdfError::Io("null".to_owned()));
        }
        Ok((high << 8) | low)
    }
}
