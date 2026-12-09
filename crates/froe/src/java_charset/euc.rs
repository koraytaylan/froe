//! `EUC_JP.Decoder` (with its `EUC_JP_LINUX` and `EUC_JP_Open`
//! subclasses) and `EUC_TW.Decoder`.

use super::double_byte::Tables;
use super::single_byte::{SingleByte, UNMAPPABLE};
use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop, tables};

/// `EUC_JP.Decoder`: ASCII, `SS2` + JIS X 0201 kana, `SS3` + JIS X 0212,
/// and JIS X 0208 pairs.
#[derive(Clone, Debug)]
pub(crate) struct EucJp {
    dec0201: SingleByte,
    dec0208: Tables,
    dec0212: Option<Tables>,
    /// `EUC_JP_Open`'s second chance for a JIS X 0208 pair.
    solaris0208: Option<Tables>,
}

impl EucJp {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        let dec0212 = format!("{prefix}dec0212");
        let solaris = format!("{prefix}DEC0208_Solaris");
        Self {
            dec0201: SingleByte::load(&format!("{prefix}dec0201.")),
            dec0208: Tables::load(&format!("{prefix}dec0208.")),
            dec0212: (!tables::is_null(&dec0212)).then(|| Tables::load(&format!("{dec0212}."))),
            solaris0208: tables::class(&solaris).map(|_| Tables::load(&format!("{solaris}."))),
        }
    }

    /// `decodeDouble(byte1, byte2)`.
    fn decode_double(&self, b1: i32, b2: i32) -> u16 {
        if b1 == 0x8e {
            if b2 < 0x80 {
                return UNMAPPABLE;
            }
            return self.dec0201.decode(b2 as u8);
        }
        let unit = self.dec0208.decode_double(b1 - 0x80, b2 - 0x80);
        match &self.solaris0208 {
            Some(solaris) if unit == UNMAPPABLE => solaris.decode_double(b1 - 0x80, b2 - 0x80),
            _ => unit,
        }
    }
}

impl DecodeLoop for EucJp {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let sp = src.position;
            let b1 = i32::from(src.array[sp]);
            let mut size = 1;
            let unit = if b1 & 0x80 == 0 {
                b1 as u16
            } else if b1 == 0x8f {
                if sp + 3 > src.limit {
                    return CoderResult::Underflow;
                }
                size += 2;
                let Some(dec0212) = &self.dec0212 else {
                    return CoderResult::Unmappable(size);
                };
                let (c1, c2) = (i32::from(src.array[sp + 1]), i32::from(src.array[sp + 2]));
                dec0212.decode_double(c1 - 0x80, c2 - 0x80)
            } else {
                if sp + 2 > src.limit {
                    return CoderResult::Underflow;
                }
                size += 1;
                self.decode_double(b1, i32::from(src.array[sp + 1]))
            };
            if unit == UNMAPPABLE {
                return CoderResult::Unmappable(size);
            }
            if dst.remaining() < 1 {
                return CoderResult::Overflow;
            }
            dst.put(unit);
            src.position += size;
        }
        CoderResult::Underflow
    }
}

/// `EUC_TW.Decoder`: CNS 11643 plane 1 pairs and `SS2`-introduced planes.
#[derive(Clone, Debug)]
pub(crate) struct EucTw {
    planes: &'static [Vec<u16>],
    supplementary: &'static [u8],
    plane_index: &'static [u8],
}

/// The `EUC_TW` table's bounds.
const B_MIN: i32 = 0xa1;
const B_MAX: i32 = 0xfe;
const SEGMENT: i32 = B_MAX - B_MIN + 1;

impl EucTw {
    /// The decoder over the image's `EUC_TWMapping`.
    pub(super) fn new() -> Self {
        Self {
            planes: tables::strings("x-EUC-TW/b2c"),
            supplementary: tables::bytes("x-EUC-TW/b2cIsSupp"),
            plane_index: tables::bytes("x-EUC-TW/cnspToIndex"),
        }
    }

    /// `decode(b1, b2, p, c1, c2)`: one or two units, or `None`.
    pub(super) fn decode(&self, b1: i32, b2: i32, plane: usize) -> Option<([u16; 2], usize)> {
        if !(B_MIN..=B_MAX).contains(&b1) || !(B_MIN..=B_MAX).contains(&b2) {
            return None;
        }
        let index = ((b1 - B_MIN) * SEGMENT + b2 - B_MIN) as usize;
        let unit = self.planes[plane][index];
        if unit == UNMAPPABLE {
            return None;
        }
        if self.supplementary[index] & (1 << plane) == 0 {
            return Some(([unit, 0], 1));
        }
        let code_point = 0x20000 + u32::from(unit);
        let high = (((code_point - 0x10000) >> 10) + 0xd800) as u16;
        let low = (((code_point - 0x10000) & 0x3ff) + 0xdc00) as u16;
        Some(([high, low], 2))
    }

    /// `decodeSingleOrReplace(b1, b2, p, replace)`.
    pub(super) fn decode_single_or_replace(
        &self,
        b1: i32,
        b2: i32,
        plane: usize,
        replace: u16,
    ) -> u16 {
        if !(B_MIN..=B_MAX).contains(&b1) || !(B_MIN..=B_MAX).contains(&b2) {
            return replace;
        }
        let index = ((b1 - B_MIN) * SEGMENT + b2 - B_MIN) as usize;
        let unit = self.planes[plane][index];
        if unit == UNMAPPABLE || self.supplementary[index] & (1 << plane) != 0 {
            return replace;
        }
        unit
    }

    fn legal(byte: i32) -> bool {
        (B_MIN..=B_MAX).contains(&byte)
    }
}

/// `SS2`.
const SS2: u8 = 0x8e;

impl DecodeLoop for EucTw {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let sp = src.position;
            let byte = src.array[sp];
            if byte == SS2 {
                if src.limit - sp < 4 {
                    return CoderResult::Underflow;
                }
                let plane = self.plane_index[usize::from(src.array[sp + 1])] as i8;
                if plane < 0 {
                    return CoderResult::Malformed(2);
                }
                let (b1, b2) = (i32::from(src.array[sp + 2]), i32::from(src.array[sp + 3]));
                let Some((units, count)) = self.decode(b1, b2, plane as usize) else {
                    if !Self::legal(b1) || !Self::legal(b2) {
                        return CoderResult::Malformed(4);
                    }
                    return CoderResult::Unmappable(4);
                };
                if dst.remaining() < count {
                    return CoderResult::Overflow;
                }
                for &unit in &units[..count] {
                    dst.put(unit);
                }
                src.position += 4;
            } else if byte < 0x80 {
                if dst.remaining() < 1 {
                    return CoderResult::Overflow;
                }
                dst.put(u16::from(byte));
                src.position += 1;
            } else {
                if src.limit - sp < 2 {
                    return CoderResult::Underflow;
                }
                let (b1, b2) = (i32::from(byte), i32::from(src.array[sp + 1]));
                let Some((units, _)) = self.decode(b1, b2, 0) else {
                    if !Self::legal(b1) || !Self::legal(b2) {
                        return CoderResult::Malformed(1);
                    }
                    return CoderResult::Unmappable(2);
                };
                if dst.remaining() < 1 {
                    return CoderResult::Overflow;
                }
                // Java writes only the first unit here, even of a pair.
                dst.put(units[0]);
                src.position += 2;
            }
        }
        CoderResult::Underflow
    }
}
