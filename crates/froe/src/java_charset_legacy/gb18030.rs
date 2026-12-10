//! `GB18030.Decoder`: ASCII, two-byte GBK pairs and four-byte sequences
//! (table-mapped, linear BMP ranges, and the supplementary planes).
//!
//! The two lookups, `decodeDouble` and `getChar`, are recorded from the
//! image's decoder for every argument the loop can pass.

use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop, tables};

/// `GB18030.Decoder` (with `IS_2000` false, as the image records).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Gb18030 {
    double: &'static [u16],
    four: &'static [u16],
}

impl Gb18030 {
    /// The decoder whose lookups are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        assert_eq!(
            tables::scalar(&format!("{prefix}GB18030.IS_2000")),
            0,
            "GB18030 IS_2000"
        );
        Self {
            double: tables::chars(&format!("{prefix}#probe.decodeDouble")),
            four: tables::chars(&format!("{prefix}#probe.getChar")),
        }
    }

    /// A four-byte sequence's units, or the malformed result.
    fn four_byte(&self, offset: usize) -> Result<([u16; 2], usize), CoderResult> {
        let unit = match offset {
            0..=0x4a62 | 0x4a71..=0x4a78 | 0x82bd..=0x830d | 0x93a9..=0x99fb => self.four[offset],
            0x4a63..=0x82bc => (offset + 0x5543) as u16,
            0x830e..=0x93a8 => (offset + 0x6557) as u16,
            0x2_e248..=0x12_e247 => {
                let code_point = offset - 0x1_e248;
                let high = ((code_point - 0x10000) / 0x400 + 0xd800) as u16;
                let low = ((code_point - 0x10000) % 0x400 + 0xdc00) as u16;
                return Ok(([high, low], 2));
            }
            _ => return Err(CoderResult::Malformed(4)),
        };
        Ok(([unit, 0], 1))
    }
}

impl DecodeLoop for Gb18030 {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let sp = src.position;
            let at = |offset: usize| usize::from(src.array[sp + offset]);
            let b1 = at(0);
            let (units, count, size) = if b1 < 0x80 {
                ([b1 as u16, 0], 1, 1)
            } else if !(0x81..=0xfe).contains(&b1) {
                return CoderResult::Malformed(1);
            } else {
                if src.limit - sp < 2 {
                    return CoderResult::Underflow;
                }
                let b2 = at(1);
                if b2 < 0x30 {
                    return CoderResult::Malformed(1);
                } else if b2 <= 0x39 {
                    if src.limit - sp < 4 {
                        return CoderResult::Underflow;
                    }
                    let b3 = at(2);
                    if !(0x81..=0xfe).contains(&b3) {
                        return CoderResult::Malformed(3);
                    }
                    let b4 = at(3);
                    if !(0x30..=0x39).contains(&b4) {
                        return CoderResult::Malformed(4);
                    }
                    if dst.remaining() < 1 {
                        return CoderResult::Overflow;
                    }
                    let offset =
                        (((b1 - 0x81) * 10 + (b2 - 0x30)) * 126 + b3 - 0x81) * 10 + b4 - 0x30;
                    match self.four_byte(offset) {
                        Ok((units, count)) => (units, count, 4),
                        Err(result) => return result,
                    }
                } else if b2 == 0x7f || b2 == 0xff || b2 < 0x40 {
                    return CoderResult::Malformed(2);
                } else {
                    ([self.double[(b1 << 8) | b2], 0], 1, 2)
                }
            };
            if dst.remaining() < count {
                return CoderResult::Overflow;
            }
            for &unit in &units[..count] {
                dst.put(unit);
            }
            src.position += size;
        }
        CoderResult::Underflow
    }
}
