//! `ISCII91.Decoder`: one table lookup per byte, with Devanagari context
//! rules (nukta and halant combinations) that hold a character back until
//! the next byte decides it.
//!
//! `StreamDecoder` resets rather than flushes its decoder at the end of
//! the stream, and this decoder has no `implReset`, so a character still
//! held back at the end is dropped, as in Java. `CharsetDecoder.decode(
//! ByteBuffer)` flushes: `implFlush` writes the held character.

use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop, tables};

const ZWNJ: u16 = 0x200c;
const ZWJ: u16 = 0x200d;
const INVALID: u16 = 0xffff;
const NUKTA: u16 = 0x093c;
const HALANT: u16 = 0x094d;
const REPLACEMENT: u16 = 0xfffd;

/// `ISCII91.Decoder`.
#[derive(Clone, Debug)]
pub(crate) struct Iscii91 {
    table: &'static [u16],
    context: u16,
    flushing: bool,
}

impl Default for Iscii91 {
    fn default() -> Self {
        Self {
            table: tables::chars("x-ISCII91/ISCII91.directMapTable"),
            context: INVALID,
            flushing: false,
        }
    }
}

/// What one byte does.
enum Action {
    /// Java's `continue` paths: write the unit if any; the state is
    /// already updated.
    Continue(Option<u16>),
    /// Write the unit, then the loop's tail: the current character
    /// becomes the context, nothing held.
    Tail(u16),
}

/// The vowels and danda a following nukta combines with.
fn nukta_form(context: u16) -> Option<u16> {
    Some(match context {
        0x0901 => 0x0950,
        0x0907 => 0x090c,
        0x0908 => 0x0961,
        0x090b => 0x0960,
        0x093f => 0x0962,
        0x0940 => 0x0963,
        0x0943 => 0x0944,
        0x0964 => 0x093d,
        _ => return None,
    })
}

impl Iscii91 {
    /// Write the held character and hold `current` instead.
    fn flush(&mut self, current: u16) -> Action {
        let held = self.context;
        self.context = current;
        Action::Continue(Some(held))
    }

    /// The decoder's switch on `current`; `Err` for an early return.
    fn action(&mut self, current: u16, room: bool) -> Result<Action, CoderResult> {
        if self.context == REPLACEMENT {
            if !room {
                return Err(CoderResult::Overflow);
            }
            self.context = INVALID;
            self.flushing = false;
            return Ok(Action::Continue(Some(REPLACEMENT)));
        }
        match current {
            0x0901 | 0x0907 | 0x0908 | 0x090b | 0x093f | 0x0940 | 0x0943 | 0x0964 => {
                if self.flushing {
                    if !room {
                        return Err(CoderResult::Overflow);
                    }
                    return Ok(self.flush(current));
                }
                self.context = current;
                self.flushing = true;
                Ok(Action::Continue(None))
            }
            INVALID => {
                if self.flushing {
                    if !room {
                        return Err(CoderResult::Overflow);
                    }
                    return Ok(self.flush(current));
                }
                Err(CoderResult::Unmappable(1))
            }
            _ => {
                if !room {
                    return Err(CoderResult::Overflow);
                }
                if let Some(unit) = nukta_form(self.context).filter(|_| current == NUKTA) {
                    return Ok(Action::Tail(unit));
                }
                if self.flushing {
                    return Ok(self.flush(current));
                }
                Ok(Action::Tail(match current {
                    NUKTA if self.context == HALANT => ZWJ,
                    HALANT if self.context == HALANT => ZWNJ,
                    unit => unit,
                }))
            }
        }
    }
}

impl DecodeLoop for Iscii91 {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let byte = src.array[src.position];
            // Java: `index < 0 ? index + 255 : index` on the signed byte.
            let index = if byte < 0x80 {
                usize::from(byte)
            } else {
                usize::from(byte) - 1
            };
            let current = self.table[index];
            match self.action(current, dst.remaining() >= 1) {
                Ok(Action::Continue(unit)) => {
                    if let Some(unit) = unit {
                        dst.put(unit);
                    }
                }
                Ok(Action::Tail(unit)) => {
                    dst.put(unit);
                    self.context = current;
                    self.flushing = false;
                }
                Err(result) => return result,
            }
            src.position += 1;
        }
        CoderResult::Underflow
    }

    fn flush(&mut self, dst: &mut CharBuf<'_>) -> CoderResult {
        if self.flushing {
            if dst.remaining() < 1 {
                return CoderResult::Overflow;
            }
            dst.put(self.context);
        }
        self.context = INVALID;
        self.flushing = false;
        CoderResult::Underflow
    }
}
