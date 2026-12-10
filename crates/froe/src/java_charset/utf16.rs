//! The UTF-16 charsets (spec §2.3.20; RFC 2781).
//!
//! `UTF-16` and `x-UTF-16LE-BOM` read a byte-order mark at the start of
//! the stream (consumed; without one, big-endian and little-endian
//! respectively); `UTF-16BE` and `UTF-16LE` take a mark as data. A low
//! surrogate alone is malformed input of 2 bytes; a high surrogate not
//! followed by a low one is malformed input of 4 bytes, both units.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::CoderResult;
use super::decoder::DecodeLoop;

/// How a UTF-16 charset treats a byte-order mark.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Bom16 {
    /// A mark at the start chooses the order, else `little` says it.
    Detect { little: bool },
    /// No mark processing; the order is fixed.
    Fixed { little: bool },
}

pub(super) struct Utf16 {
    bom: Bom16,
    /// The byte order once chosen; `None` before a detecting charset has
    /// seen the stream's first two bytes.
    little: Option<bool>,
}

impl Utf16 {
    pub(super) fn new(bom: Bom16) -> Self {
        let mut decoder = Self { bom, little: None };
        decoder.reset();
        decoder
    }
}

const fn is_high(unit: u16) -> bool {
    matches!(unit, 0xD800..=0xDBFF)
}

const fn is_low(unit: u16) -> bool {
    matches!(unit, 0xDC00..=0xDFFF)
}

impl DecodeLoop for Utf16 {
    fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
    ) -> CoderResult {
        let little = if let Some(little) = self.little {
            little
        } else {
            let Some(mark) = input.get(*read..*read + 2) else {
                return CoderResult::Underflow;
            };
            let Bom16::Detect { little } = self.bom else {
                unreachable!("a fixed order is set at reset")
            };
            let chosen = match mark {
                [0xFE, 0xFF] => false,
                [0xFF, 0xFE] => true,
                _ => little,
            };
            if mark == [0xFE, 0xFF] || mark == [0xFF, 0xFE] {
                *read += 2;
            }
            self.little = Some(chosen);
            chosen
        };
        let unit_at = |at: usize| {
            let pair = [input[at], input[at + 1]];
            if little {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            }
        };
        while input.len() - *read >= 2 {
            let unit = unit_at(*read);
            if is_low(unit) {
                return CoderResult::Malformed(2);
            }
            if is_high(unit) {
                if input.len() - *read < 4 {
                    return CoderResult::Underflow;
                }
                let low = unit_at(*read + 2);
                if !is_low(low) {
                    return CoderResult::Malformed(4);
                }
                if output.len() - *written < 2 {
                    return CoderResult::Overflow;
                }
                output[*written] = unit;
                output[*written + 1] = low;
                *written += 2;
                *read += 4;
            } else {
                let Some(slot) = output.get_mut(*written) else {
                    return CoderResult::Overflow;
                };
                *slot = unit;
                *written += 1;
                *read += 2;
            }
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.little = match self.bom {
            Bom16::Detect { .. } => None,
            Bom16::Fixed { little } => Some(little),
        };
    }
}
