//! `Lucene41`'s `ForUtil` read back: the format table at the head of
//! `.doc` and the 128-value blocks `.doc`, `.pos` and `.pay` hold
//! (`docs/analysis/lucene-4-7-codec.md` §6.1).
//!
//! The one decoder every froe reader of `Lucene41` postings shares — the
//! search reader, the term lookup and the whole-segment reader merges use
//! — so none of them can decode a width in a format the table did not
//! give it. `new ForUtil(DataInput)` reads the table; `ForUtil.readBlock`
//! reads a block's width byte, and either the all-equal escape's `VInt`
//! or the bytes this module decodes. Both are byte-source agnostic here:
//! the caller reads, this module validates and decodes.

use super::packed::{FORMAT_PACKED, FORMAT_PACKED_SINGLE_BLOCK};

/// `Lucene41PostingsFormat.BLOCK_SIZE`.
pub const BLOCK_SIZE: usize = 128;

/// `ForUtil.ALL_VALUES_EQUAL`: the width byte of a block whose 128 values
/// are one `VInt`.
pub const ALL_VALUES_EQUAL: u8 = 0;

/// `PackedInts.VERSION_START` and `VERSION_CURRENT` (`VERSION_BYTE_ALIGNED`),
/// the versions `PackedInts.checkVersion` accepts. Both give the same byte
/// count for a block of 128 values.
const PACKED_VERSIONS: std::ops::RangeInclusive<i32> = 0..=1;

/// How one bit width's blocks are packed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockFormat {
    /// `PACKED` at this many bits: values most significant bit first.
    Packed(u32),
    /// `PACKED_SINGLE_BLOCK` at this many bits: whole big-endian longs of
    /// `64 / bits` values, the first in the low bits.
    SingleBlock(u32),
}

/// `Packed64SingleBlock.isSupported`.
const fn single_block_supported(bits: u32) -> bool {
    matches!(bits, 1..=10 | 12 | 16 | 21 | 32)
}

/// `ForUtil`'s table: per bit width 1 to 32, the format and the bits each
/// value takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForUtilFormats {
    formats: [BlockFormat; 33],
}

impl ForUtilFormats {
    /// `new ForUtil(DataInput)`: the packed-integer version, then one
    /// `VInt` per width, `format << 5 | (bits - 1)`, each from
    /// `read_vint`.
    ///
    /// # Errors
    ///
    /// `read_vint`'s, or `refuse`'s for a version or format `PackedInts`
    /// does not know.
    pub fn read<Error>(
        mut read_vint: impl FnMut() -> Result<i32, Error>,
        refuse: impl Fn(String) -> Error,
    ) -> Result<Self, Error> {
        let version = read_vint()?;
        if !PACKED_VERSIONS.contains(&version) {
            return Err(refuse(format!("PackedInts version {version}")));
        }
        let mut formats = [BlockFormat::Packed(0); 33];
        for slot in formats.iter_mut().skip(1) {
            let code = read_vint()?;
            let bits = (code & 31) as u32 + 1;
            *slot = match code as u32 >> 5 {
                id if id == FORMAT_PACKED as u32 => BlockFormat::Packed(bits),
                id if id == FORMAT_PACKED_SINGLE_BLOCK as u32 && single_block_supported(bits) => {
                    BlockFormat::SingleBlock(bits)
                }
                _ => return Err(refuse(format!("a ForUtil format code {code}"))),
            };
        }
        Ok(Self { formats })
    }

    /// The bytes a block of width byte `width` holds after that byte;
    /// `None` for the all-equal escape, whose value is a `VInt`.
    ///
    /// # Errors
    ///
    /// A width past 32, as a message.
    pub fn encoded_length(&self, width: u8) -> Result<Option<usize>, String> {
        if width == ALL_VALUES_EQUAL {
            return Ok(None);
        }
        match self.formats.get(usize::from(width)) {
            Some(BlockFormat::Packed(bits)) => Ok(Some((BLOCK_SIZE * *bits as usize).div_ceil(8))),
            Some(BlockFormat::SingleBlock(bits)) => {
                Ok(Some(BLOCK_SIZE.div_ceil((64 / bits) as usize) * 8))
            }
            None => Err(format!("a block of {width} bits per value")),
        }
    }

    /// Whether a block of width byte `width` is `PACKED_SINGLE_BLOCK`.
    #[must_use]
    pub fn is_single_block(&self, width: u8) -> bool {
        matches!(
            self.formats.get(usize::from(width)),
            Some(BlockFormat::SingleBlock(_))
        )
    }

    /// `ForUtil.readBlock`'s decoding of the [`encoded_length`] bytes
    /// after width byte `width` into `values`; a short `bytes` reads as
    /// zeros.
    ///
    /// [`encoded_length`]: Self::encoded_length
    pub fn decode(&self, width: u8, bytes: &[u8], values: &mut [i32; BLOCK_SIZE]) {
        match self.formats.get(usize::from(width)) {
            Some(BlockFormat::Packed(bits)) => {
                let bits = *bits;
                let mask = (1u64 << bits) - 1;
                let mut held = 0u64;
                let mut held_bits = 0u32;
                let mut source = bytes.iter();
                for value in values.iter_mut() {
                    while held_bits < bits {
                        held = (held << 8) | u64::from(*source.next().unwrap_or(&0));
                        held_bits += 8;
                    }
                    held_bits -= bits;
                    *value = ((held >> held_bits) & mask) as u32 as i32;
                }
            }
            Some(BlockFormat::SingleBlock(bits)) => {
                let bits = *bits;
                let per_long = (64 / bits) as usize;
                let mask = (1u64 << bits) - 1;
                for (at, value) in values.iter_mut().enumerate() {
                    let long = bytes
                        .get((at / per_long) * 8..(at / per_long) * 8 + 8)
                        .and_then(|long| <[u8; 8]>::try_from(long).ok())
                        .map_or(0, u64::from_be_bytes);
                    let shift = (at % per_long) as u32 * bits;
                    *value = ((long >> shift) & mask) as u32 as i32;
                }
            }
            None => values.fill(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(codes: impl Fn(u32) -> i32) -> ForUtilFormats {
        let mut entries = vec![1];
        entries.extend((1..=32).map(codes));
        let mut entries = entries.into_iter();
        ForUtilFormats::read(|| Ok::<_, String>(entries.next().unwrap_or(0)), |m| m).unwrap()
    }

    fn froe_table() -> ForUtilFormats {
        table(|bits| (super::super::packed::for_util_format(bits) << 5) | (bits as i32 - 1))
    }

    #[test]
    fn single_block_widths_decode_low_bits_first() {
        let formats = froe_table();
        // Two bits, 32 values to a long: the first value in the low bits.
        assert_eq!(formats.encoded_length(2).unwrap(), Some(32));
        let mut bytes = vec![0u8; 32];
        bytes[7] = 0b1001_1001; // values 0..4 of the first long: 1, 2, 1, 2
        let mut values = [0; BLOCK_SIZE];
        formats.decode(2, &bytes, &mut values);
        assert_eq!(&values[..5], &[1, 2, 1, 2, 0]);
    }

    #[test]
    fn packed_widths_decode_high_bits_first() {
        let formats = froe_table();
        assert_eq!(formats.encoded_length(3).unwrap(), Some(48));
        let mut bytes = vec![0u8; 48];
        bytes[0] = 0b0010_1000; // 001, 010, 00…
        let mut values = [0; BLOCK_SIZE];
        formats.decode(3, &bytes, &mut values);
        assert_eq!(&values[..3], &[1, 2, 0]);
    }

    #[test]
    fn the_table_refuses_unknown_formats() {
        let mut entries = vec![1, 2 << 5].into_iter();
        let refused = ForUtilFormats::read(|| Ok::<_, String>(entries.next().unwrap_or(0)), |m| m);
        assert!(refused.unwrap_err().contains("format code"));
        // 11 bits has no single-block form.
        let mut entries = std::iter::once(1)
            .chain((1..=32).map(|bits| {
                if bits == 11 {
                    (1 << 5) | 0b1010
                } else {
                    bits - 1
                }
            }))
            .collect::<Vec<i32>>()
            .into_iter();
        let refused = ForUtilFormats::read(|| Ok::<_, String>(entries.next().unwrap_or(0)), |m| m);
        assert!(refused.is_err());
        assert!(froe_table().encoded_length(33).is_err());
    }
}
