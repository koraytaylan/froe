//! `FontBox`'s `DataInput` and `CFFDataInput`: a byte buffer with a
//! position that may be set anywhere (a read outside the buffer answers -1,
//! which the typed reads turn into an `EOFException`).

use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The `EOFException` the reads throw.
fn end_of_file() -> PdfError {
    PdfError::Io("EOFException".to_owned())
}

/// A `DataInput` over a byte buffer.
#[derive(Debug)]
pub(super) struct Input<'a> {
    /// `inputBuffer`.
    data: &'a [u8],
    /// `bufferPosition` (any `int`).
    position: i32,
}

impl<'a> Input<'a> {
    /// `new DataInput(buffer)`.
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// `length()`.
    pub(super) fn length(&self) -> i32 {
        i32::try_from(self.data.len()).unwrap_or(i32::MAX)
    }

    /// `hasRemaining()`.
    pub(super) fn has_remaining(&self) -> bool {
        self.position < self.length()
    }

    /// `getPosition()`.
    pub(super) fn position(&self) -> i32 {
        self.position
    }

    /// `setPosition(position)`.
    pub(super) fn set_position(&mut self, position: i32) {
        self.position = position;
    }

    /// The byte at a position, if inside the buffer.
    fn byte_at(&self, position: i64) -> Option<u8> {
        usize::try_from(position)
            .ok()
            .and_then(|index| self.data.get(index))
            .copied()
    }

    /// `read()`: the byte (advancing) or -1 (not advancing).
    fn read(&mut self) -> i32 {
        match self.byte_at(i64::from(self.position)) {
            Some(byte) => {
                self.position = self.position.wrapping_add(1);
                i32::from(byte)
            }
            None => -1,
        }
    }

    /// `readUnsignedByte()` (`readCard8()`).
    pub(super) fn read_unsigned_byte(&mut self) -> PdfResult<i32> {
        let byte = self.read();
        if byte < 0 {
            return Err(end_of_file());
        }
        Ok(byte)
    }

    /// `readUnsignedShort()` (`readCard16()`, `readSID()`).
    pub(super) fn read_unsigned_short(&mut self) -> PdfResult<i32> {
        let high = self.read();
        let low = self.read();
        if (high | low) < 0 {
            return Err(end_of_file());
        }
        Ok(high << 8 | low)
    }

    /// `readShort()`.
    pub(super) fn read_short(&mut self) -> PdfResult<i16> {
        Ok(self.read_unsigned_short()? as i16)
    }

    /// `readInt()`.
    pub(super) fn read_int(&mut self) -> PdfResult<i32> {
        let bytes = [self.read(), self.read(), self.read(), self.read()];
        if (bytes[0] | bytes[1] | bytes[2] | bytes[3]) < 0 {
            return Err(end_of_file());
        }
        Ok(bytes[0] << 24 | bytes[1] << 16 | bytes[2] << 8 | bytes[3])
    }

    /// `readBytes(length)`: a negative length is an `IOException`, too few
    /// bytes an `EOFException`, a negative position an
    /// `ArrayIndexOutOfBoundsException` from `System.arraycopy`.
    pub(super) fn read_bytes(&mut self, length: i32) -> PdfResult<&'a [u8]> {
        if length < 0 {
            return Err(PdfError::Io("length is negative".to_owned()));
        }
        if self.length().wrapping_sub(self.position) < length {
            return Err(end_of_file());
        }
        let (Ok(start), Ok(count)) = (usize::try_from(self.position), usize::try_from(length))
        else {
            return Err(PdfError::Runtime(
                "ArrayIndexOutOfBoundsException: arraycopy: source index out of bounds".to_owned(),
            ));
        };
        let bytes = self.data.get(start..start + count).ok_or_else(|| {
            PdfError::Runtime("ArrayIndexOutOfBoundsException: arraycopy".to_owned())
        })?;
        self.position = self.position.wrapping_add(length);
        Ok(bytes)
    }

    /// `readOffSize()`: 1 to 4.
    pub(super) fn read_offset_size(&mut self) -> PdfResult<i32> {
        let size = self.read_unsigned_byte()?;
        if !(1..=4).contains(&size) {
            return Err(PdfError::Io(format!(
                "Illegal (< 1 or > 4) offSize value {size} in CFF font"
            )));
        }
        Ok(size)
    }

    /// `readOffset(offSize)`.
    pub(super) fn read_offset(&mut self, size: i32) -> PdfResult<i32> {
        let mut value = 0_i32;
        for _ in 0..size {
            value = value << 8 | self.read_unsigned_byte()?;
        }
        Ok(value)
    }
}
