//! `sun.nio.cs.SingleByte.Decoder`'s per-byte lookup over a `b2c` table,
//! which the EUC-JP decoders use for their JIS X 0201 half, and the
//! unmappable marker every table of the earlier port shares.

use super::tables;

/// `CharsetMapping.UNMAPPABLE_DECODING`.
pub(super) const UNMAPPABLE: u16 = 0xfffd;

/// `SingleByte.Decoder`'s table: one lookup per byte, `U+FFFD` meaning
/// unmappable.
#[derive(Clone, Debug)]
pub(super) struct SingleByte {
    b2c: &'static [u16],
}

impl SingleByte {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        let b2c = tables::chars(&format!("{prefix}b2c"));
        assert_eq!(b2c.len(), 256, "SingleByte b2c of {prefix}");
        Self { b2c }
    }

    /// `decode(byte)`: Java indexes `b2c` by the signed byte plus 128.
    pub(super) fn decode(&self, byte: u8) -> u16 {
        self.b2c[usize::from(byte ^ 0x80)]
    }
}
