//! IBM's EUC decoders: `IBM964.Decoder` (EUC-TW), `IBM33722.Decoder` and
//! `IBM29626C.Decoder` (EUC-JP variants).
//!
//! `IBM29626C`'s pair lookups consult an IBM943 encoder and search
//! strings; the generator records `decodeDouble` and `decodeDoubleG3` for
//! every byte pair instead.

use super::single_byte::UNMAPPABLE;
use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop, tables};

const SS2: u8 = 0x8e;
const SS3: u8 = 0x8f;

/// Which IBM decoder, with its tables.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Ibm964 {
        single: &'static [u16],
        g1: &'static [u16],
        /// Planes `0xa2`, `0xac`, `0xad`.
        g2: [&'static [u16]; 3],
    },
    Ibm33722 {
        single: &'static [u16],
        g1: &'static [u16],
        g2: &'static [u16],
        g3: &'static [u16],
    },
    Ibm29626C {
        double: &'static [u16],
        g3: &'static [u16],
    },
}

/// One IBM EUC decoder.
#[derive(Clone, Copy, Debug)]
pub(crate) struct IbmEuc {
    kind: Kind,
}

/// A byte of `0xa1..=0xfe`.
fn in_range(byte: u8) -> bool {
    (0xa1..=0xfe).contains(&byte)
}

/// The index of a `0xa1..=0xfe` pair in a 94 × 94 table.
fn index(b1: u8, b2: u8) -> usize {
    usize::from(b1 - 0xa1) * 94 + usize::from(b2 - 0xa1)
}

impl IbmEuc {
    /// The decoder of class `class` whose fields are recorded under
    /// `prefix`.
    pub(super) fn load(prefix: &str, class: &str) -> Self {
        let chars = |field: &str| tables::chars(&format!("{prefix}{field}"));
        let kind = match class {
            "sun.nio.cs.ext.IBM964$Decoder" => Kind::Ibm964 {
                single: chars("byteToCharTable"),
                g1: chars("mappingTableG1"),
                g2: [
                    chars("mappingTableG2a2"),
                    chars("mappingTableG2ac"),
                    chars("mappingTableG2ad"),
                ],
            },
            "sun.nio.cs.ext.IBM33722$Decoder" => Kind::Ibm33722 {
                single: chars("byteToCharTable"),
                g1: chars("mappingTableG1"),
                g2: chars("mappingTableG2"),
                g3: chars("mappingTableG3"),
            },
            _ => Kind::Ibm29626C {
                double: chars("#probe.decodeDouble"),
                g3: chars("#probe.decodeDoubleG3"),
            },
        };
        Self { kind }
    }

    /// One character at `sp`: the unit and its length, or the result to
    /// return.
    fn next(&self, src: &ByteBuf<'_>, sp: usize) -> Result<(u16, usize), CoderResult> {
        match self.kind {
            Kind::Ibm964 { single, g1, g2 } => decode_964(src, sp, single, g1, g2),
            Kind::Ibm33722 { single, g1, g2, g3 } => decode_33722(src, sp, single, g1, g2, g3),
            Kind::Ibm29626C { double, g3 } => decode_29626c(src, sp, double, g3),
        }
    }
}

/// The G1 pair (`0xa1..=0xfe` lead) both 964 and 33722 share, and their
/// single bytes.
fn single_or_g1(
    src: &ByteBuf<'_>,
    sp: usize,
    single: &[u16],
    g1: &[u16],
) -> Result<(u16, usize), CoderResult> {
    let b1 = src.array[sp];
    if b1 <= 0x9f {
        return Ok((single[usize::from(b1)], 1));
    }
    if !in_range(b1) {
        return Err(CoderResult::Malformed(1));
    }
    if src.limit - sp < 2 {
        return Err(CoderResult::Underflow);
    }
    let b2 = src.array[sp + 1];
    if !in_range(b2) {
        return Err(CoderResult::Malformed(2));
    }
    Ok((g1[index(b1, b2)], 2))
}

fn decode_964(
    src: &ByteBuf<'_>,
    sp: usize,
    single: &[u16],
    g1: &[u16],
    g2: [&[u16]; 3],
) -> Result<(u16, usize), CoderResult> {
    match src.array[sp] {
        SS2 => {
            if src.limit - sp < 4 {
                return Err(CoderResult::Underflow);
            }
            let plane = match src.array[sp + 1] {
                0xa2 => g2[0],
                0xac => g2[1],
                0xad => g2[2],
                _ => return Err(CoderResult::Malformed(2)),
            };
            let (b1, b2) = (src.array[sp + 2], src.array[sp + 3]);
            if !in_range(b1) {
                return Err(CoderResult::Malformed(3));
            }
            if !in_range(b2) {
                return Err(CoderResult::Malformed(4));
            }
            Ok((plane[index(b1, b2)], 4))
        }
        SS3 => Err(CoderResult::Malformed(1)),
        _ => single_or_g1(src, sp, single, g1),
    }
}

fn decode_33722(
    src: &ByteBuf<'_>,
    sp: usize,
    single: &[u16],
    g1: &[u16],
    g2: &[u16],
    g3: &[u16],
) -> Result<(u16, usize), CoderResult> {
    match src.array[sp] {
        SS2 => {
            if src.limit - sp < 2 {
                return Err(CoderResult::Underflow);
            }
            let b1 = src.array[sp + 1];
            if !in_range(b1) {
                return Err(CoderResult::Malformed(2));
            }
            Ok((g2[usize::from(b1 - 0xa1)], 2))
        }
        SS3 => {
            if src.limit - sp < 3 {
                return Err(CoderResult::Underflow);
            }
            let (b1, b2) = (src.array[sp + 1], src.array[sp + 2]);
            if !in_range(b1) {
                return Err(CoderResult::Malformed(2));
            }
            if !in_range(b2) {
                return Err(CoderResult::Malformed(3));
            }
            Ok((g3[index(b1, b2)], 3))
        }
        _ => single_or_g1(src, sp, single, g1),
    }
}

fn decode_29626c(
    src: &ByteBuf<'_>,
    sp: usize,
    double: &[u16],
    g3: &[u16],
) -> Result<(u16, usize), CoderResult> {
    let b1 = src.array[sp];
    // `decodeSingle`: everything below 0xa0 but SS2 and SS3 is itself.
    if b1 < 0xa0 && b1 != SS2 && b1 != SS3 {
        return Ok((u16::from(b1), 1));
    }
    if b1 == SS3 {
        if sp + 3 > src.limit {
            return Err(CoderResult::Underflow);
        }
        let pair = (usize::from(src.array[sp + 1]) << 8) | usize::from(src.array[sp + 2]);
        return Ok((g3[pair], 3));
    }
    if sp + 2 > src.limit {
        return Err(CoderResult::Underflow);
    }
    let pair = (usize::from(b1) << 8) | usize::from(src.array[sp + 1]);
    Ok((double[pair], 2))
}

impl DecodeLoop for IbmEuc {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let (unit, size) = match self.next(src, src.position) {
                Ok(next) => next,
                Err(result) => return result,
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
