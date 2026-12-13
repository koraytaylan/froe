//! A Lucene `DataInput` over bytes already in memory.
//!
//! Every read is bounds-checked: a malformed file is an
//! [`Error::InvalidFormat`] naming the file and the offset, never a panic.

use crate::error::{Error, Result};
use crate::index::lucene::CODEC_MAGIC;

/// A cursor over one file's bytes.
pub(crate) struct ByteInput<'bytes> {
    name: &'bytes str,
    bytes: &'bytes [u8],
    at: usize,
}

impl<'bytes> ByteInput<'bytes> {
    /// A cursor at the start of `bytes`, which `name` names in errors.
    pub(crate) const fn new(name: &'bytes str, bytes: &'bytes [u8]) -> Self {
        Self { name, bytes, at: 0 }
    }

    /// The failure at the current offset.
    pub(crate) fn malformed(&self, details: impl std::fmt::Display) -> Error {
        Error::InvalidFormat {
            details: format!("{} at offset {}: {details}", self.name, self.at),
        }
    }

    /// Where the cursor stands.
    pub(crate) const fn position(&self) -> usize {
        self.at
    }

    /// The file's length.
    pub(crate) const fn length(&self) -> usize {
        self.bytes.len()
    }

    /// Moves the cursor.
    pub(crate) fn seek(&mut self, at: usize) -> Result<()> {
        if at > self.bytes.len() {
            return Err(self.malformed(format!("a seek to {at} past the end")));
        }
        self.at = at;
        Ok(())
    }

    /// `count` bytes.
    pub(crate) fn take(&mut self, count: usize) -> Result<&'bytes [u8]> {
        let end = self
            .at
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| self.malformed(format!("{count} bytes past the end")))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    /// One byte.
    pub(crate) fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    /// A big-endian `Int`.
    pub(crate) fn int(&mut self) -> Result<i32> {
        let bytes = self.take(4)?;
        Ok(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// A big-endian `Long`.
    pub(crate) fn long(&mut self) -> Result<i64> {
        let bytes = self.take(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(i64::from_be_bytes(array))
    }

    /// `readVInt`: up to five bytes, the fifth contributing its low four
    /// bits, so `-1` reads back from its five-byte form.
    pub(crate) fn vint(&mut self) -> Result<i32> {
        let mut value = 0u32;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value as i32);
            }
        }
        Err(self.malformed("a VInt longer than five bytes"))
    }

    /// `readVLong`: up to nine bytes.
    pub(crate) fn vlong(&mut self) -> Result<i64> {
        let mut value = 0u64;
        for shift in (0..63).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value as i64);
            }
        }
        Err(self.malformed("a VLong longer than nine bytes"))
    }

    /// A non-negative `VInt` used as a count or a length.
    pub(crate) fn length_vint(&mut self) -> Result<usize> {
        let value = self.vint()?;
        usize::try_from(value).map_err(|_| self.malformed(format!("a negative length {value}")))
    }

    /// `readString`: a `VInt` byte length and modified UTF-8, which for
    /// every string Lucene writes here is UTF-8.
    pub(crate) fn string(&mut self) -> Result<String> {
        let length = self.length_vint()?;
        let bytes = self.take(length)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    /// `readStringStringMap`.
    pub(crate) fn string_map(&mut self) -> Result<Vec<(String, String)>> {
        let count = self.int()?;
        let count = usize::try_from(count)
            .map_err(|_| self.malformed(format!("a negative map size {count}")))?;
        let mut map = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            let key = self.string()?;
            let value = self.string()?;
            map.push((key, value));
        }
        Ok(map)
    }

    /// `CodecUtil.checkHeader`, returning the version.
    pub(crate) fn header(&mut self, codec: &str, minimum: i32, maximum: i32) -> Result<i32> {
        let magic = self.int()?;
        if magic != CODEC_MAGIC {
            return Err(self.malformed(format!("codec magic {magic:#x}")));
        }
        let name = self.string()?;
        if name != codec {
            return Err(self.malformed(format!("codec {name}, where {codec} was expected")));
        }
        let version = self.int()?;
        if !(minimum..=maximum).contains(&version) {
            return Err(self.malformed(format!("{codec} version {version}")));
        }
        Ok(version)
    }
}

/// `PackedInts` `PACKED` values, most significant bit first.
pub(crate) fn unpack(bytes: &[u8], count: usize, bits: u32) -> Vec<u64> {
    let mut values = Vec::with_capacity(count.min(1 << 20));
    let mut bit = 0usize;
    for _ in 0..count {
        let mut value = 0u64;
        for _ in 0..bits {
            let set = bytes
                .get(bit / 8)
                .is_some_and(|byte| byte & (0x80 >> (bit % 8)) != 0);
            value = (value << 1) | u64::from(set);
            bit += 1;
        }
        values.push(value);
    }
    values
}

/// `ceil(count * bits / 8)`, or `None` if `count * bits` overflows `usize`.
pub(crate) const fn packed_length(count: usize, bits: u32) -> Option<usize> {
    match count.checked_mul(bits as usize) {
        Some(total_bits) => Some(total_bits.div_ceil(8)),
        None => None,
    }
}

/// `BitUtil.zigZagDecode`.
pub(crate) const fn zig_zag_decode(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}
