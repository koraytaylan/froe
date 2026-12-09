//! The one-byte decoders: `sun.nio.cs.SingleByte.Decoder` over each
//! charset's `b2c` table, `US_ASCII.Decoder` and `ISO_8859_1.Decoder`.

use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop, tables};

/// `CharsetMapping.UNMAPPABLE_DECODING`.
pub(super) const UNMAPPABLE: u16 = 0xfffd;

/// `SingleByte.Decoder`: one table lookup per byte, `U+FFFD` in the table
/// meaning unmappable.
#[derive(Clone, Debug)]
pub(crate) struct SingleByte {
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

impl DecodeLoop for SingleByte {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        let mut limit = src.limit;
        let mut result = CoderResult::Underflow;
        if dst.remaining() < src.remaining() {
            limit = src.position + dst.remaining();
            result = CoderResult::Overflow;
        }
        while src.position < limit {
            let unit = self.decode(src.array[src.position]);
            if unit == UNMAPPABLE {
                return CoderResult::Unmappable(1);
            }
            dst.put(unit);
            src.position += 1;
        }
        result
    }
}

/// `US_ASCII.Decoder`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UsAscii;

impl DecodeLoop for UsAscii {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        let count = src.remaining().min(dst.remaining());
        let mut decoded = 0;
        while decoded < count && src.array[src.position] < 0x80 {
            dst.put(u16::from(src.array[src.position]));
            src.position += 1;
            decoded += 1;
        }
        if src.position < src.limit {
            if dst.remaining() == 0 {
                return CoderResult::Overflow;
            }
            return CoderResult::Malformed(1);
        }
        CoderResult::Underflow
    }
}

/// `ISO_8859_1.Decoder`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Latin1;

impl DecodeLoop for Latin1 {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        let count = src.remaining().min(dst.remaining());
        for _ in 0..count {
            dst.put(u16::from(src.array[src.position]));
            src.position += 1;
        }
        if src.remaining() > dst.remaining() {
            return CoderResult::Overflow;
        }
        CoderResult::Underflow
    }
}
