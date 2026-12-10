//! The UTF-32 charsets (spec §2.3.21; Unicode Standard ch. 3, UAX #19).
//!
//! The first four bytes of a stream are checked for a byte-order mark:
//! `UTF-32` takes either order's mark (without one, big-endian); the
//! big-endian charsets consume a big-endian mark and the little-endian
//! ones a little-endian mark, any other mark being data. A value up to
//! U+FFFF is one unit, surrogates included; up to U+10FFFF a surrogate
//! pair; anything larger malformed input of 4 bytes.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::CoderResult;
use super::decoder::DecodeLoop;

/// How a UTF-32 charset treats a byte-order mark.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Bom32 {
    /// Either order's mark chooses the order; big-endian without one.
    Detect,
    /// A mark of its own order is consumed.
    Own { little: bool },
}

pub(super) struct Utf32 {
    bom: Bom32,
    /// The byte order once the start of the stream was seen.
    little: Option<bool>,
}

impl Utf32 {
    pub(super) fn new(bom: Bom32) -> Self {
        Self { bom, little: None }
    }
}

const BIG_MARK: [u8; 4] = [0x00, 0x00, 0xFE, 0xFF];
const LITTLE_MARK: [u8; 4] = [0xFF, 0xFE, 0x00, 0x00];

impl DecodeLoop for Utf32 {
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
            let Some(start) = input.get(*read..*read + 4) else {
                return CoderResult::Underflow;
            };
            let (little, consumed) = match self.bom {
                Bom32::Detect if start == BIG_MARK => (false, true),
                Bom32::Detect if start == LITTLE_MARK => (true, true),
                Bom32::Detect => (false, false),
                Bom32::Own { little } => {
                    (little, start == if little { LITTLE_MARK } else { BIG_MARK })
                }
            };
            if consumed {
                *read += 4;
            }
            self.little = Some(little);
            little
        };
        while let Some(bytes) = input.get(*read..*read + 4) {
            let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
            let value = if little {
                u32::from_le_bytes(bytes)
            } else {
                u32::from_be_bytes(bytes)
            };
            match value {
                0..=0xFFFF => {
                    let Some(slot) = output.get_mut(*written) else {
                        return CoderResult::Overflow;
                    };
                    *slot = value as u16;
                    *written += 1;
                }
                0x1_0000..=0x10_FFFF => {
                    if output.len() - *written < 2 {
                        return CoderResult::Overflow;
                    }
                    let offset = value - 0x1_0000;
                    output[*written] = 0xD800 | (offset >> 10) as u16;
                    output[*written + 1] = 0xDC00 | (offset & 0x3FF) as u16;
                    *written += 2;
                }
                _ => return CoderResult::Malformed(4),
            }
            *read += 4;
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.little = None;
    }
}
