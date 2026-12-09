//! The JDK's Unicode decoders as `InputStreamReader` drives them: whole
//! input, malformed sequences replaced by U+FFFD one malformed length at a
//! time, a truncated sequence at the end replaced once.
//!
//! `sun.nio.cs.UTF_8`, `CESU_8`, `UnicodeDecoder` (the UTF-16 family) and
//! `UTF_32Coder` of JDK 21.

use super::JavaDecoder;

/// U+FFFD, every JDK decoder's replacement.
const REPLACEMENT: u16 = 0xFFFD;

/// A byte order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ByteOrder {
    /// Big-endian.
    Big,
    /// Little-endian.
    Little,
}

/// One of the JDK's Unicode decoders.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum UnicodeDecoder {
    /// `UTF-8`.
    Utf8,
    /// `CESU-8`: UTF-8 without four-byte forms, surrogates taken as they are.
    Cesu8,
    /// A UTF-16 decoder: the order it expects (`None` reads a byte order
    /// mark) and the order it falls back to without one.
    Utf16 {
        /// The order fixed by the charset, `None` for a mark-reading one.
        expected: Option<ByteOrder>,
        /// The order without a mark.
        fallback: ByteOrder,
    },
    /// A UTF-32 decoder; `None` reads a byte order mark.
    Utf32 {
        /// The order fixed by the charset.
        expected: Option<ByteOrder>,
    },
}

impl UnicodeDecoder {
    /// The decoder of a charset by its canonical name.
    pub(crate) fn named(name: &str) -> Option<Self> {
        let utf16 = |expected, fallback| Self::Utf16 { expected, fallback };
        Some(match name {
            "UTF-8" => Self::Utf8,
            "CESU-8" => Self::Cesu8,
            "UTF-16" => utf16(None, ByteOrder::Big),
            "UTF-16BE" => utf16(Some(ByteOrder::Big), ByteOrder::Big),
            "UTF-16LE" => utf16(Some(ByteOrder::Little), ByteOrder::Little),
            "x-UTF-16LE-BOM" => utf16(None, ByteOrder::Little),
            "UTF-32" => Self::Utf32 { expected: None },
            "UTF-32BE" | "X-UTF-32BE-BOM" => Self::Utf32 {
                expected: Some(ByteOrder::Big),
            },
            "UTF-32LE" | "X-UTF-32LE-BOM" => Self::Utf32 {
                expected: Some(ByteOrder::Little),
            },
            _ => return None,
        })
    }
}

impl JavaDecoder for UnicodeDecoder {
    fn decode(&self, bytes: &[u8]) -> Vec<u16> {
        let mut out = Vec::with_capacity(bytes.len());
        match *self {
            Self::Utf8 => decode_utf8(bytes, true, &mut out),
            Self::Cesu8 => decode_utf8(bytes, false, &mut out),
            Self::Utf16 { expected, fallback } => decode_utf16(bytes, expected, fallback, &mut out),
            Self::Utf32 { expected } => decode_utf32(bytes, expected, &mut out),
        }
        out
    }
}

const fn is_continuation(byte: u8) -> bool {
    byte & 0xC0 == 0x80
}

/// `malformedN(src, 3)`: one byte when the second cannot follow the lead,
/// else two.
const fn malformed_three(lead: u8, second: u8) -> usize {
    if (lead == 0xE0 && second & 0xE0 == 0x80) || !is_continuation(second) {
        1
    } else {
        2
    }
}

/// `isMalformed4_2`.
const fn malformed_four_second(lead: u8, second: u8) -> bool {
    (lead == 0xF0 && (second < 0x90 || second > 0xBF))
        || (lead == 0xF4 && second & 0xF0 != 0x80)
        || !is_continuation(second)
}

/// `malformedN(src, 4)`.
fn malformed_four(rest: &[u8]) -> usize {
    let (lead, second) = (rest[0], rest[1]);
    if lead > 0xF4 || malformed_four_second(lead, second) {
        return 1;
    }
    if !is_continuation(rest[2]) {
        return 2;
    }
    3
}

/// What one step of the UTF-8 loop does.
enum Step {
    /// Units decoded from this many bytes.
    Units(usize, [u16; 2], usize),
    /// A malformed sequence of this many bytes.
    Malformed(usize),
    /// Too few bytes left: the rest is one malformed sequence.
    Truncated,
}

/// `UTF_8.Decoder.decodeArrayLoop` (and `CESU_8`'s, without four-byte forms
/// and with surrogates accepted), one sequence.
fn utf8_step(rest: &[u8], four_byte_forms: bool) -> Step {
    let lead = rest[0];
    let remaining = rest.len();
    if lead < 0x80 {
        return Step::Units(1, [u16::from(lead), 0], 1);
    }
    if lead & 0xE0 == 0xC0 && lead & 0x1E != 0 {
        if remaining < 2 {
            return Step::Truncated;
        }
        if !is_continuation(rest[1]) {
            return Step::Malformed(1);
        }
        let unit = (u16::from(lead & 0x1F) << 6) | u16::from(rest[1] & 0x3F);
        return Step::Units(2, [unit, 0], 1);
    }
    if lead & 0xF0 == 0xE0 {
        if remaining < 3 {
            if remaining > 1 && malformed_three(lead, rest[1]) == 1 {
                return Step::Malformed(1);
            }
            return Step::Truncated;
        }
        let (second, third) = (rest[1], rest[2]);
        if (lead == 0xE0 && second & 0xE0 == 0x80)
            || !is_continuation(second)
            || !is_continuation(third)
        {
            return Step::Malformed(malformed_three(lead, second));
        }
        let unit = (u16::from(lead & 0x0F) << 12)
            | (u16::from(second & 0x3F) << 6)
            | u16::from(third & 0x3F);
        if four_byte_forms && (0xD800..=0xDFFF).contains(&unit) {
            return Step::Malformed(3);
        }
        return Step::Units(3, [unit, 0], 1);
    }
    if four_byte_forms && lead & 0xF8 == 0xF0 {
        return utf8_four(rest);
    }
    Step::Malformed(1)
}

/// A four-byte form of `UTF_8`.
fn utf8_four(rest: &[u8]) -> Step {
    let lead = rest[0];
    let remaining = rest.len();
    if remaining < 4 {
        if lead > 0xF4 || (remaining > 1 && malformed_four_second(lead, rest[1])) {
            return Step::Malformed(1);
        }
        if remaining > 2 && !is_continuation(rest[2]) {
            return Step::Malformed(2);
        }
        return Step::Truncated;
    }
    let point = (u32::from(lead & 0x07) << 18)
        | (u32::from(rest[1] & 0x3F) << 12)
        | (u32::from(rest[2] & 0x3F) << 6)
        | u32::from(rest[3] & 0x3F);
    let well_formed = rest[1..4].iter().all(|&byte| is_continuation(byte))
        && (0x1_0000..=0x10_FFFF).contains(&point);
    if !well_formed {
        return Step::Malformed(malformed_four(rest));
    }
    let offset = point - 0x1_0000;
    let high = u16::try_from(0xD800 + (offset >> 10)).unwrap_or(REPLACEMENT);
    let low = u16::try_from(0xDC00 + (offset & 0x3FF)).unwrap_or(REPLACEMENT);
    Step::Units(4, [high, low], 2)
}

fn decode_utf8(bytes: &[u8], four_byte_forms: bool, out: &mut Vec<u16>) {
    let mut at = 0;
    while at < bytes.len() {
        match utf8_step(&bytes[at..], four_byte_forms) {
            Step::Units(length, units, count) => {
                out.extend_from_slice(&units[..count]);
                at += length;
            }
            Step::Malformed(length) => {
                out.push(REPLACEMENT);
                at += length;
            }
            Step::Truncated => {
                out.push(REPLACEMENT);
                at = bytes.len();
            }
        }
    }
}

fn unit_in(pair: &[u8], order: ByteOrder) -> u16 {
    match order {
        ByteOrder::Big => u16::from_be_bytes([pair[0], pair[1]]),
        ByteOrder::Little => u16::from_le_bytes([pair[0], pair[1]]),
    }
}

/// `UnicodeDecoder.decodeLoop`.
fn decode_utf16(
    bytes: &[u8],
    expected: Option<ByteOrder>,
    fallback: ByteOrder,
    out: &mut Vec<u16>,
) {
    let mut order = expected;
    let mut at = 0;
    while bytes.len() - at > 1 {
        let current = if let Some(current) = order {
            current
        } else {
            let mark = u16::from_be_bytes([bytes[at], bytes[at + 1]]);
            if mark == 0xFEFF || mark == 0xFFFE {
                order = Some(if mark == 0xFEFF {
                    ByteOrder::Big
                } else {
                    ByteOrder::Little
                });
                at += 2;
                continue;
            }
            order = Some(fallback);
            fallback
        };
        let unit = unit_in(&bytes[at..], current);
        if (0xD800..=0xDBFF).contains(&unit) {
            if bytes.len() - at < 4 {
                break;
            }
            let low = unit_in(&bytes[at + 2..], current);
            if !(0xDC00..=0xDFFF).contains(&low) {
                out.push(REPLACEMENT);
                at += 4;
                continue;
            }
            out.extend_from_slice(&[unit, low]);
            at += 4;
            continue;
        }
        out.push(if (0xDC00..=0xDFFF).contains(&unit) {
            REPLACEMENT
        } else {
            unit
        });
        at += 2;
    }
    if at < bytes.len() {
        out.push(REPLACEMENT);
    }
}

/// `UTF_32Coder.Decoder.decodeLoop`.
fn decode_utf32(bytes: &[u8], expected: Option<ByteOrder>, out: &mut Vec<u16>) {
    let mut at = 0;
    let mut order = ByteOrder::Big;
    if bytes.len() >= 4 {
        let mark = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if mark == 0x0000_FEFF && expected != Some(ByteOrder::Little) {
            at = 4;
        } else if mark == 0xFFFE_0000 && expected != Some(ByteOrder::Big) {
            order = ByteOrder::Little;
            at = 4;
        } else {
            order = expected.unwrap_or(ByteOrder::Big);
        }
    }
    while bytes.len() - at >= 4 {
        let quad = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        let point = match order {
            ByteOrder::Big => u32::from_be_bytes(quad),
            ByteOrder::Little => u32::from_le_bytes(quad),
        };
        at += 4;
        if let Ok(unit) = u16::try_from(point) {
            out.push(unit);
        } else if point <= 0x10_FFFF {
            let offset = point - 0x1_0000;
            out.push(u16::try_from(0xD800 + (offset >> 10)).unwrap_or(REPLACEMENT));
            out.push(u16::try_from(0xDC00 + (offset & 0x3FF)).unwrap_or(REPLACEMENT));
        } else {
            out.push(REPLACEMENT);
        }
    }
    if at < bytes.len() {
        out.push(REPLACEMENT);
    }
}
