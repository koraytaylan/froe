//! `FontBox`'s `MemoryTTFDataStream` and the readers `TTFDataStream`
//! builds on it: big-endian reads over the whole font program, where a
//! read past the end yields `-1` and the multi-byte readers turn that into
//! an `EOFException`.

use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font::java::int_to_float;

/// The `EOFException` the readers throw.
pub(super) fn end_of_file() -> PdfError {
    PdfError::Io("EOFException".to_owned())
}

/// `MemoryTTFDataStream`: the font program and a position in it.
pub(super) struct DataStream<'a> {
    /// The bytes.
    data: &'a [u8],
    /// `currentPosition`, a Java `int` that a seek may put past the end.
    position: usize,
}

impl<'a> DataStream<'a> {
    /// A stream at position 0.
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// `getOriginalDataSize`.
    pub(super) fn size(&self) -> i64 {
        self.data.len() as i64
    }

    /// `getCurrentPosition`.
    pub(super) fn position(&self) -> i64 {
        self.position as i64
    }

    /// `seek`: any position from 0 to `Integer.MAX_VALUE`.
    pub(super) fn seek(&mut self, position: i64) -> PdfResult<()> {
        if !(0..=i64::from(i32::MAX)).contains(&position) {
            return Err(PdfError::Io(format!("Illegal seek position: {position}")));
        }
        self.position = position as usize;
        Ok(())
    }

    /// `read()`: the next byte, or -1 at the end.
    pub(super) fn read(&mut self) -> i32 {
        match self.data.get(self.position) {
            Some(&byte) => {
                self.position += 1;
                i32::from(byte)
            }
            None => -1,
        }
    }

    /// `readUnsignedShort`.
    pub(super) fn read_unsigned_short(&mut self) -> PdfResult<i32> {
        let high = self.read();
        let low = self.read();
        if (high | low) < 0 {
            return Err(end_of_file());
        }
        Ok((high << 8) + low)
    }

    /// `readSignedShort`.
    pub(super) fn read_signed_short(&mut self) -> PdfResult<i16> {
        Ok(self.read_unsigned_short()? as u16 as i16)
    }

    /// `readUnsignedInt`: only the last byte's end is checked, which is
    /// the same thing since every read after the end is also -1.
    pub(super) fn read_unsigned_int(&mut self) -> PdfResult<i64> {
        let mut value = 0_i64;
        for _ in 0..4 {
            let byte = self.read();
            if byte < 0 {
                return Err(end_of_file());
            }
            value = (value << 8) + i64::from(byte);
        }
        Ok(value)
    }

    /// `readUnsignedByte`.
    pub(super) fn read_unsigned_byte(&mut self) -> PdfResult<i32> {
        match self.read() {
            -1 => Err(PdfError::Io("EOFException: premature EOF".to_owned())),
            byte => Ok(byte),
        }
    }

    /// `readSignedByte`: -1 at the end, without an exception.
    pub(super) fn read_signed_byte(&mut self) -> i32 {
        let byte = self.read();
        if byte <= 127 { byte } else { byte - 256 }
    }

    /// `read32Fixed`, in `float` arithmetic.
    pub(super) fn read_32_fixed(&mut self) -> PdfResult<f32> {
        let mut value = f32::from(self.read_signed_short()?);
        value += int_to_float(self.read_unsigned_short()?) / 65536_f32;
        Ok(value)
    }

    /// `readLong` (two `readSignedInt`s), as `readInternationalDate` reads
    /// a date; the value itself is not kept.
    pub(super) fn skip_long(&mut self) -> PdfResult<()> {
        for _ in 0..2 {
            let bytes = [self.read(), self.read(), self.read(), self.read()];
            if bytes.iter().any(|&byte| byte < 0) {
                return Err(end_of_file());
            }
        }
        Ok(())
    }

    /// `read(int)`: exactly `count` bytes, or an `IOException`.
    pub(super) fn read_bytes(&mut self, count: usize) -> PdfResult<&'a [u8]> {
        let end = self.position.checked_add(count);
        if let Some(bytes) = end.and_then(|end| self.data.get(self.position..end)) {
            self.position += count;
            return Ok(bytes);
        }
        self.position = self.position.max(self.data.len());
        Err(PdfError::Io(
            "Unexpected end of TTF stream reached".to_owned(),
        ))
    }

    /// `readUnsignedShortArray`.
    pub(super) fn read_unsigned_shorts(&mut self, count: usize) -> PdfResult<Vec<i32>> {
        (0..count).map(|_| self.read_unsigned_short()).collect()
    }
}
