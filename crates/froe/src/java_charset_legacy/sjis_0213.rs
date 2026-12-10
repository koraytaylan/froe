//! `SJIS_0213.Decoder` and its `MS932_0213` subclass.
//!
//! Their lookups (`decodeSingle`, `decodeDouble`, and `decodeDoubleEx`
//! for surrogate pairs and composed pairs) come from `sjis0213.dat`
//! through `CharsetMapping`; the generator records each for every byte
//! and byte pair from the image's decoders.

use super::single_byte::UNMAPPABLE;
use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop, tables};

/// `SJIS_0213.Decoder`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sjis0213 {
    single: &'static [u16],
    double: &'static [u16],
    /// Two units per byte pair; `0, 0` where `decodeDoubleEx` is null.
    pairs: &'static [u16],
}

impl Sjis0213 {
    /// The decoder whose lookups are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        Self {
            single: tables::chars(&format!("{prefix}#probe.decodeSingle")),
            double: tables::chars(&format!("{prefix}#probe.decodeDouble")),
            pairs: tables::chars(&format!("{prefix}#probe.decodeDoubleEx")),
        }
    }
}

impl DecodeLoop for Sjis0213 {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let sp = src.position;
            let b1 = usize::from(src.array[sp]);
            let mut unit = self.single[b1];
            let mut size = 1;
            let mut pair = None;
            if unit == UNMAPPABLE {
                if src.limit - sp < 2 {
                    return CoderResult::Underflow;
                }
                let b2 = usize::from(src.array[sp + 1]);
                let index = (b1 << 8) | b2;
                unit = self.double[index];
                size = 2;
                if unit == UNMAPPABLE {
                    let units = [self.pairs[2 * index], self.pairs[2 * index + 1]];
                    if units == [0, 0] {
                        return if self.single[b2] == UNMAPPABLE {
                            CoderResult::Unmappable(2)
                        } else {
                            CoderResult::Unmappable(1)
                        };
                    }
                    pair = Some(units);
                }
            }
            if let Some(units) = pair {
                if dst.remaining() < 2 {
                    return CoderResult::Overflow;
                }
                dst.put(units[0]);
                dst.put(units[1]);
            } else {
                if dst.remaining() < 1 {
                    return CoderResult::Overflow;
                }
                dst.put(unit);
            }
            src.position += size;
        }
        CoderResult::Underflow
    }
}
