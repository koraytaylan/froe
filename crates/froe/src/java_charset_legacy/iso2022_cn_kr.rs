//! `ISO2022_CN.Decoder` (`ISO-2022-CN`, `x-ISO-2022-CN-CNS`,
//! `x-ISO-2022-CN-GB`) and `ISO2022_KR.Decoder`.

use super::double_byte::Tables;
use super::euc::EucTw;
use super::single_byte::UNMAPPABLE;
use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop};

const ESC: u8 = 0x1b;
const SO: u8 = 0x0e;
const SI: u8 = 0x0f;
const SS2_7: u8 = 0x4e;
const SS3_7: u8 = 0x4f;

/// `ISO2022_CN.Decoder`: GB 2312 or CNS 11643 plane 1 after `SO`, planes
/// 2 and 3 through single shifts, and other bytes passed through as
/// Latin-1.
#[derive(Clone, Debug)]
pub(crate) struct Iso2022Cn {
    gb2312: Tables,
    cns: EucTw,
    shift_out: bool,
    cns_designated: bool,
}

/// What an escape sequence did.
enum Escape {
    /// A designation of this many bytes.
    Designation(usize),
    /// A single-shifted character, four bytes.
    Character(u16),
}

impl Iso2022Cn {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        Self {
            gb2312: Tables::load(&format!("{prefix}GB2312.")),
            cns: EucTw::new(),
            shift_out: false,
            cns_designated: false,
        }
    }

    /// The escape sequence at `sp`, Java's `inputSize` growing as it reads.
    fn escape(&mut self, src: &ByteBuf<'_>, sp: usize, room: bool) -> Result<Escape, CoderResult> {
        self.cns_designated = false;
        let limit = src.limit;
        let byte = |offset: usize| src.array[sp + offset];
        if sp + 2 > limit {
            return Err(CoderResult::Underflow);
        }
        let b2 = byte(1);
        if b2 & 0x80 != 0 {
            return Err(CoderResult::Malformed(2));
        }
        if b2 == b'$' {
            if sp + 3 > limit {
                return Err(CoderResult::Underflow);
            }
            let b3 = byte(2);
            if b3 & 0x80 != 0 {
                return Err(CoderResult::Malformed(3));
            }
            if b3 == b'A' {
                return Ok(Escape::Designation(3));
            }
            if !matches!(b3, b')' | b'*' | b'+') {
                return Err(CoderResult::Malformed(3));
            }
            if sp + 4 > limit {
                return Err(CoderResult::Underflow);
            }
            match (b3, byte(3)) {
                (b')', b'A') | (b'*', b'H') | (b'+', b'I') => {}
                (b')', b'G') => self.cns_designated = true,
                _ => return Err(CoderResult::Malformed(4)),
            }
            return Ok(Escape::Designation(4));
        }
        if b2 == SS2_7 || b2 == SS3_7 {
            if sp + 4 > limit {
                return Err(CoderResult::Underflow);
            }
            if !room {
                return Err(CoderResult::Overflow);
            }
            let plane = if b2 == SS2_7 { 1 } else { 2 };
            let unit = self.cns.decode_single_or_replace(
                i32::from(byte(2) | 0x80),
                i32::from(byte(3) | 0x80),
                plane,
                UNMAPPABLE,
            );
            if unit == UNMAPPABLE {
                return Err(CoderResult::Unmappable(4));
            }
            return Ok(Escape::Character(unit));
        }
        Err(CoderResult::Malformed(2))
    }

    /// `SODecode(b1, b2, currentSODesig)`.
    fn shifted(&self, b1: u8, b2: u8) -> u16 {
        let (b1, b2) = (i32::from(b1 | 0x80), i32::from(b2 | 0x80));
        if self.cns_designated {
            self.cns.decode_single_or_replace(b1, b2, 0, UNMAPPABLE)
        } else {
            self.gb2312.decode_double(b1, b2)
        }
    }
}

impl DecodeLoop for Iso2022Cn {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let mut b1 = src.array[src.position];
            while matches!(b1, ESC | SO | SI) {
                let sp = src.position;
                let size = match b1 {
                    ESC => match self.escape(src, sp, dst.remaining() >= 1) {
                        Ok(Escape::Designation(size)) => size,
                        Ok(Escape::Character(unit)) => {
                            dst.put(unit);
                            4
                        }
                        Err(result) => return result,
                    },
                    SO => {
                        self.shift_out = true;
                        1
                    }
                    _ => {
                        self.shift_out = false;
                        1
                    }
                };
                src.position += size;
                if src.position + 1 > src.limit {
                    return CoderResult::Underflow;
                }
                b1 = src.array[src.position];
            }
            if dst.remaining() < 1 {
                return CoderResult::Overflow;
            }
            if self.shift_out {
                let sp = src.position;
                if sp + 2 > src.limit {
                    return CoderResult::Underflow;
                }
                let unit = self.shifted(b1, src.array[sp + 1]);
                if unit == UNMAPPABLE {
                    return CoderResult::Unmappable(2);
                }
                dst.put(unit);
                src.position += 2;
            } else {
                dst.put(u16::from(b1));
                src.position += 1;
            }
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.shift_out = false;
        self.cns_designated = false;
    }
}

/// `ISO2022_KR.Decoder`: KS C 5601 after `SO`; single shifts and
/// unmapped pairs decode to U+FFFD without an error.
#[derive(Clone, Debug)]
pub(crate) struct Iso2022Kr {
    ksc5601: Tables,
    shift_out: bool,
}

/// `SOD`, the designator `ESC $ ) C` after its `ESC`.
const DESIGNATOR: [u8; 3] = [b'$', b')', b'C'];

impl Iso2022Kr {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        Self {
            ksc5601: Tables::load(&format!("{prefix}KSC5601.")),
            shift_out: false,
        }
    }
}

impl DecodeLoop for Iso2022Kr {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let sp = src.position;
            let b1 = src.array[sp];
            let size = match b1 {
                SO => {
                    self.shift_out = true;
                    1
                }
                SI => {
                    self.shift_out = false;
                    1
                }
                ESC => {
                    if src.limit - sp - 1 < DESIGNATOR.len() {
                        return CoderResult::Underflow;
                    }
                    if src.array[sp + 1..sp + 4] == DESIGNATOR {
                        4
                    } else if matches!(src.array[sp + 1], SS2_7 | SS3_7) {
                        if dst.remaining() < 1 {
                            return CoderResult::Overflow;
                        }
                        dst.put(UNMAPPABLE);
                        4
                    } else {
                        return CoderResult::Malformed(2);
                    }
                }
                _ => {
                    if dst.remaining() < 1 {
                        return CoderResult::Overflow;
                    }
                    if self.shift_out {
                        if src.limit - sp < 2 {
                            return CoderResult::Underflow;
                        }
                        let b2 = src.array[sp + 1];
                        dst.put(
                            self.ksc5601
                                .decode_double(i32::from(b1 | 0x80), i32::from(b2 | 0x80)),
                        );
                        2
                    } else {
                        dst.put(u16::from(b1));
                        1
                    }
                }
            };
            src.position += size;
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.shift_out = false;
    }
}
