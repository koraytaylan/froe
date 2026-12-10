//! UTF-8 and CESU-8 (spec §2.3.18–2.3.19; Unicode Standard ch. 3 table
//! 3-7, RFC 3629, Unicode TR #26).
//!
//! A sequence's bytes are checked as they arrive: a byte that cannot
//! continue the sequence ends it as malformed input covering the bytes
//! before it (1 for a bad lead or second byte, 2 for a bad third, 3 for a
//! bad fourth), even when the rest of the sequence is not yet available.
//! UTF-8 refuses a three-byte encoding of a surrogate as malformed input of
//! all three bytes; CESU-8 decodes it to the surrogate unit and has no
//! four-byte form.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::CoderResult;
use super::decoder::DecodeLoop;

pub(super) struct Utf8 {
    cesu: bool,
}

impl Utf8 {
    pub(super) fn new(cesu: bool) -> Self {
        Self { cesu }
    }

    /// The length of the sequence `lead` starts, `None` if it starts none.
    fn length(&self, lead: u8) -> Option<usize> {
        match lead {
            0xC2..=0xDF => Some(2),
            0xE0..=0xEF => Some(3),
            0xF0..=0xF4 if !self.cesu => Some(4),
            _ => None,
        }
    }
}

const fn continues(byte: u8) -> bool {
    byte & 0xC0 == 0x80
}

/// Whether `second` may follow `lead`: the ranges of table 3-7, which
/// exclude overlong forms and values past U+10FFFF.
const fn second_fits(lead: u8, second: u8) -> bool {
    match lead {
        0xE0 => matches!(second, 0xA0..=0xBF),
        0xF0 => matches!(second, 0x90..=0xBF),
        0xF4 => matches!(second, 0x80..=0x8F),
        _ => continues(second),
    }
}

impl DecodeLoop for Utf8 {
    fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
    ) -> CoderResult {
        while let Some(&lead) = input.get(*read) {
            if lead < 0x80 {
                let Some(slot) = output.get_mut(*written) else {
                    return CoderResult::Overflow;
                };
                *slot = u16::from(lead);
                *written += 1;
                *read += 1;
                continue;
            }
            let Some(length) = self.length(lead) else {
                return CoderResult::Malformed(1);
            };
            let rest = &input[*read..];
            // A full output stops before a two-byte form whose bytes are
            // all present, even a malformed one; the longer forms check
            // their bytes first (probed through reporting reads).
            if length == 2 && rest.len() >= 2 && *written == output.len() {
                return CoderResult::Overflow;
            }
            if let Some(&second) = rest.get(1)
                && !second_fits(lead, second)
            {
                return CoderResult::Malformed(1);
            }
            for (at, &byte) in rest.iter().enumerate().take(length).skip(2) {
                // With all four bytes of a four-byte form present and its
                // second and third valid, room for the surrogate pair is
                // checked before the fourth (probed: a read with one unit of
                // room stops there even when the fourth is not a
                // continuation).
                if at == 3 && output.len() - *written < 2 {
                    return CoderResult::Overflow;
                }
                if !continues(byte) {
                    return CoderResult::Malformed(at);
                }
            }
            if rest.len() < length {
                return CoderResult::Underflow;
            }
            let payload = rest[1..length]
                .iter()
                .fold(u32::from(lead) & (0x7F >> length), |value, &byte| {
                    value << 6 | u32::from(byte & 0x3F)
                });
            if payload > 0xFFFF {
                if output.len() - *written < 2 {
                    return CoderResult::Overflow;
                }
                let offset = payload - 0x1_0000;
                output[*written] = 0xD800 | (offset >> 10) as u16;
                output[*written + 1] = 0xDC00 | (offset & 0x3FF) as u16;
                *written += 2;
            } else {
                if !self.cesu && (0xD800..0xE000).contains(&payload) {
                    return CoderResult::Malformed(3);
                }
                let Some(slot) = output.get_mut(*written) else {
                    return CoderResult::Overflow;
                };
                *slot = payload as u16;
                *written += 1;
            }
            *read += length;
        }
        CoderResult::Underflow
    }
}
