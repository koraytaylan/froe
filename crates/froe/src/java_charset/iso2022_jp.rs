//! `ISO2022_JP.Decoder`, the decoder of `ISO-2022-JP`, `ISO-2022-JP-2`,
//! `x-windows-50220`, `x-windows-50221` and `x-windows-iso2022jp`, which
//! differ only in their JIS X 0208 and JIS X 0212 tables.

use super::double_byte::Tables;
use super::single_byte::UNMAPPABLE;
use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop, tables};

/// The decoder's states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ascii,
    Jisx0201,
    Jisx0208,
    Jisx0212,
    Kana,
    ShiftOut,
}

const ESC: u8 = 0x1b;
const SO: u8 = 0x0e;
const SI: u8 = 0x0f;

/// `ISO2022_JP.Decoder`.
#[derive(Clone, Debug)]
pub(crate) struct Iso2022Jp {
    dec0208: Tables,
    dec0212: Option<Tables>,
    current: State,
    previous: State,
}

impl Iso2022Jp {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        let dec0212 = format!("{prefix}dec0212");
        Self {
            dec0208: Tables::load(&format!("{prefix}dec0208.")),
            dec0212: (!tables::is_null(&dec0212)).then(|| Tables::load(&format!("{dec0212}."))),
            current: State::Ascii,
            previous: State::Ascii,
        }
    }

    /// An escape sequence at `sp`: its length, the underflow, or the
    /// malformed result.
    fn escape(&mut self, src: &ByteBuf<'_>, sp: usize) -> Result<usize, CoderResult> {
        if sp + 3 > src.limit {
            return Err(CoderResult::Underflow);
        }
        let state = match (src.array[sp + 1], src.array[sp + 2]) {
            (b'(', b'B') => State::Ascii,
            (b'(', b'J') => State::Jisx0201,
            (b'(', b'I') => State::Kana,
            (b'$', b'@' | b'B') => State::Jisx0208,
            (b'$', b'(') if self.dec0212.is_some() => {
                if sp + 4 > src.limit {
                    return Err(CoderResult::Underflow);
                }
                if src.array[sp + 3] != b'D' {
                    return Err(CoderResult::Malformed(4));
                }
                self.current = State::Jisx0212;
                return Ok(4);
            }
            (b'(' | b'$', _) => return Err(CoderResult::Malformed(3)),
            _ => return Err(CoderResult::Malformed(2)),
        };
        self.current = state;
        Ok(3)
    }
}

impl DecodeLoop for Iso2022Jp {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let sp = src.position;
            let b1 = src.array[sp];
            if b1 & 0x80 != 0 {
                return CoderResult::Malformed(1);
            }
            match b1 {
                ESC => match self.escape(src, sp) {
                    Ok(size) => {
                        src.position += size;
                        continue;
                    }
                    Err(result) => return result,
                },
                SO => {
                    self.previous = self.current;
                    self.current = State::ShiftOut;
                    src.position += 1;
                    continue;
                }
                SI => {
                    self.current = self.previous;
                    src.position += 1;
                    continue;
                }
                _ => {}
            }
            if dst.remaining() < 1 {
                return CoderResult::Overflow;
            }
            let mut size = 1;
            let unit = match self.current {
                State::Ascii => u16::from(b1),
                State::Jisx0201 => match b1 {
                    0x5c => 0x00a5,
                    0x7e => 0x203e,
                    _ => u16::from(b1),
                },
                State::Jisx0208 | State::Jisx0212 => {
                    if sp + 2 > src.limit {
                        return CoderResult::Underflow;
                    }
                    size = 2;
                    let table = match (self.current, &self.dec0212) {
                        (State::Jisx0212, Some(dec0212)) => dec0212,
                        _ => &self.dec0208,
                    };
                    let unit = table.decode_double(i32::from(b1), i32::from(src.array[sp + 1]));
                    if unit == UNMAPPABLE {
                        return CoderResult::Unmappable(2);
                    }
                    unit
                }
                State::Kana | State::ShiftOut => {
                    if b1 > 0x5f {
                        return CoderResult::Malformed(1);
                    }
                    u16::from(b1) + 0xff40
                }
            };
            dst.put(unit);
            src.position += size;
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.current = State::Ascii;
        self.previous = State::Ascii;
    }
}
