//! fontbox's `MemoryTTFDataStream`: the whole font in memory, a position
//! that `seek` may put past the end, `read()` answering -1 (without moving)
//! there, and the multi-byte reads failing with an `EOFException` when the
//! data runs out.

use crate::tika::sink::{Halt, Step};

/// The failure of a read: an `IOException`, which fails the parse.
pub(super) fn fail<T>(reason: &str) -> Step<T> {
    Err(Halt::failed(format!(
        "TikaException: TrueType font: {reason}"
    )))
}

/// Loop iterations allowed before the parse is refused: the counts in a
/// font are unsigned shorts and tables can be revisited through offsets, so
/// a hostile font can make fontbox read billions of times without failing.
const BUDGET: u64 = 50_000_000;

/// The font data and the stream position.
pub(super) struct Data<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) position: u64,
    budget: u64,
}

impl<'a> Data<'a> {
    /// A stream over `bytes`, at 0.
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            position: 0,
            budget: BUDGET,
        }
    }

    /// `getOriginalDataSize`.
    pub(super) fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    /// Counts a unit of work; refuses the parse past the budget.
    pub(super) fn spend(&mut self, units: u64) -> Step {
        self.budget = self.budget.checked_sub(units).ok_or_else(|| {
            Halt::unsupported("a font whose tables make fontbox loop more than 50 million times")
        })?;
        Ok(())
    }

    /// `seek`: negative or past `Integer.MAX_VALUE` is an `IOException`.
    pub(super) fn seek(&mut self, position: i64) -> Step {
        if !(0..=i64::from(i32::MAX)).contains(&position) {
            return fail("Illegal seek position");
        }
        self.position = position as u64;
        Ok(())
    }

    /// `read()`: the byte, or `None` (-1) at the end, where the position
    /// stays.
    pub(super) fn byte(&mut self) -> Option<u8> {
        let byte = usize::try_from(self.position)
            .ok()
            .and_then(|at| self.bytes.get(at))
            .copied()?;
        self.position += 1;
        Some(byte)
    }

    /// Whether `n` more bytes are there.
    pub(super) fn has(&self, n: u64) -> bool {
        self.position.saturating_add(n) <= self.size()
    }

    /// `n` bytes (`read(int)`, the multi-byte reads), or the parse fails.
    pub(super) fn take(&mut self, n: u64) -> Step<&'a [u8]> {
        if n == 0 {
            return Ok(&[]);
        }
        if !self.has(n) {
            self.position = self.position.max(self.size());
            return fail("premature EOF");
        }
        let start = self.position as usize;
        self.position += n;
        Ok(&self.bytes[start..start + n as usize])
    }

    /// `readUnsignedShort`.
    pub(super) fn u16(&mut self) -> Step<u32> {
        let bytes = self.take(2)?;
        Ok(u32::from(bytes[0]) << 8 | u32::from(bytes[1]))
    }

    /// `readSignedShort`.
    pub(super) fn i16(&mut self) -> Step<i16> {
        Ok(self.u16()? as u16 as i16)
    }

    /// `readUnsignedInt`.
    pub(super) fn u32(&mut self) -> Step<u64> {
        let bytes = self.take(4)?;
        Ok(u64::from(u32::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3],
        ])))
    }

    /// `readLong`.
    pub(super) fn i64(&mut self) -> Step<i64> {
        let bytes = self.take(8)?;
        let mut array = [0; 8];
        array.copy_from_slice(bytes);
        Ok(i64::from_be_bytes(array))
    }

    /// `read32Fixed`: a signed short plus the fraction, in float arithmetic.
    pub(super) fn fixed(&mut self) -> Step<f32> {
        let integer = f32::from(self.i16()?);
        let fraction = f32::from(self.u16()? as u16) / 65536.0;
        Ok(integer + fraction)
    }

    /// `readString(4)` as bytes (ISO-8859-1).
    pub(super) fn tag(&mut self) -> Step<[u8; 4]> {
        let bytes = self.take(4)?;
        Ok([bytes[0], bytes[1], bytes[2], bytes[3]])
    }
}
