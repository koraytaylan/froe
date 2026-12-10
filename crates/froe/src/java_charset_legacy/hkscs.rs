//! `HKSCS.Decoder`, the decoder of `Big5-HKSCS`, `x-Big5-HKSCS-2001`,
//! `x-MS950-HKSCS` and `x-MS950-HKSCS-XP`: an HKSCS pair is looked up in
//! the BMP table, then the supplementary table (`U+2xxxx`), then the base
//! Big5 (or MS950) decoder.

use super::double_byte::Tables;
use super::single_byte::UNMAPPABLE;
use super::tables::{self, Row};
use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop};

/// `HKSCS.Decoder.b2Min`, `b2Max`.
const B2_MIN: usize = 0x40;
const B2_MAX: usize = 0xfe;

/// One HKSCS decoder.
#[derive(Clone, Debug)]
pub(crate) struct Hkscs {
    base: Tables,
    bmp: Vec<Option<&'static [u16]>>,
    /// `None` for `x-MS950-HKSCS-XP`, whose `decodeDoubleEx` is always
    /// unmappable.
    supplementary: Option<Vec<Option<&'static [u16]>>>,
}

fn load_rows(key: &str) -> Vec<Option<&'static [u16]>> {
    tables::rows(key)
        .iter()
        .map(|row| match row {
            Row::SharedUnmappable | Row::Null => None,
            Row::Chars(chars) => Some(chars.as_slice()),
        })
        .collect()
}

fn cell(rows: &[Option<&'static [u16]>], b1: usize, b2: usize) -> u16 {
    rows[b1].map_or(UNMAPPABLE, |row| row[b2 - B2_MIN])
}

impl Hkscs {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        let supplementary = format!("{prefix}b2cSupp");
        Self {
            base: Tables::load(&format!("{prefix}big5Dec.")),
            bmp: load_rows(&format!("{prefix}b2cBmp")),
            supplementary: (!tables::is_null(&supplementary)).then(|| load_rows(&supplementary)),
        }
    }
}

impl DecodeLoop for Hkscs {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let sp = src.position;
            let b1 = usize::from(src.array[sp]);
            let mut unit = self.base.decode_single(b1);
            let mut size = 1;
            let mut supplementary = false;
            if unit == UNMAPPABLE {
                if src.limit - sp < 2 {
                    return CoderResult::Underflow;
                }
                let b2 = usize::from(src.array[sp + 1]);
                size = 2;
                if !(B2_MIN..=B2_MAX).contains(&b2) {
                    return CoderResult::Unmappable(2);
                }
                unit = cell(&self.bmp, b1, b2);
                if unit == UNMAPPABLE {
                    unit = self
                        .supplementary
                        .as_ref()
                        .map_or(UNMAPPABLE, |rows| cell(rows, b1, b2));
                    if unit == UNMAPPABLE {
                        unit = self.base.decode_double(b1 as i32, b2 as i32);
                        if unit == UNMAPPABLE {
                            return CoderResult::Unmappable(2);
                        }
                    } else {
                        supplementary = true;
                    }
                }
            }
            if supplementary {
                if dst.remaining() < 2 {
                    return CoderResult::Overflow;
                }
                push_supplementary(dst, 0x20000 + u32::from(unit));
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

/// `Character.highSurrogate(cp)`, `lowSurrogate(cp)`.
fn push_supplementary(dst: &mut CharBuf<'_>, code_point: u32) {
    dst.put((((code_point - 0x10000) >> 10) + 0xd800) as u16);
    dst.put((((code_point - 0x10000) & 0x3ff) + 0xdc00) as u16);
}
