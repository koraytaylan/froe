//! `sun.nio.cs.DoubleByte`'s decoders: `Decoder`, `Decoder_DBCSONLY`,
//! `Decoder_EUC_SIM` and the stateful `Decoder_EBCDIC`, over each
//! charset's `b2c`/`b2cSB` tables.

use super::single_byte::UNMAPPABLE;
use super::tables::{self, Row};
use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop};

/// The tables one `DoubleByte.Decoder` holds.
#[derive(Clone, Debug)]
pub(crate) struct Tables {
    /// `b2c`, a row per lead byte; `None` for the shared
    /// `B2C_UNMAPPABLE` row, which the decoder compares by identity.
    rows: Vec<Option<&'static [u16]>>,
    /// `b2cSB`.
    single: &'static [u16],
    b2_min: usize,
    b2_max: usize,
}

impl Tables {
    /// The tables recorded under `prefix` (`b2c`, `b2cSB`, `b2Min`,
    /// `b2Max`).
    pub(super) fn load(prefix: &str) -> Self {
        let rows = tables::rows(&format!("{prefix}b2c"))
            .iter()
            .map(|row| match row {
                Row::SharedUnmappable => None,
                Row::Chars(chars) => Some(chars.as_slice()),
                Row::Null => panic!("DoubleByte b2c of {prefix} has a null row"),
            })
            .collect();
        Self {
            rows,
            single: tables::chars(&format!("{prefix}b2cSB")),
            b2_min: tables::scalar(&format!("{prefix}b2Min")) as usize,
            b2_max: tables::scalar(&format!("{prefix}b2Max")) as usize,
        }
    }

    /// `decodeSingle(b)`.
    pub(super) fn decode_single(&self, byte: usize) -> u16 {
        self.single[byte]
    }

    /// `b2c[b1][b2 - b2Min]` for a `b2` within `b2Min..=b2Max`.
    fn cell(&self, b1: usize, b2: usize) -> u16 {
        match self.rows[b1] {
            Some(row) => row[b2 - self.b2_min],
            None => UNMAPPABLE,
        }
    }

    /// The lookup the decode loops make: `UNMAPPABLE` outside
    /// `b2Min..=b2Max`.
    fn lookup(&self, b1: usize, b2: usize) -> u16 {
        if b2 < self.b2_min || b2 > self.b2_max {
            return UNMAPPABLE;
        }
        self.cell(b1, b2)
    }

    /// `decodeDouble(b1, b2)`, which other decoders call with arguments
    /// that may lie outside a byte.
    pub(super) fn decode_double(&self, b1: i32, b2: i32) -> u16 {
        // Java tests `b1 > b2c.length`, so `b1 == 256` would throw; no
        // caller passes it.
        if b1 < 0 || b1 as usize >= self.rows.len() || b2 < 0 {
            return UNMAPPABLE;
        }
        self.lookup(b1 as usize, b2 as usize)
    }

    /// Whether `b2c[b]` is the shared unmappable row.
    fn is_unmappable_row(&self, byte: usize) -> bool {
        self.rows[byte].is_none()
    }
}

/// Which `DoubleByte.Decoder` subclass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Variant {
    /// `DoubleByte.Decoder`.
    Plain,
    /// `Decoder_DBCSONLY`: every result an unmappable pair (its `b2cSB` is
    /// all unmappable, which the recorded table already is).
    DbcsOnly,
    /// `Decoder_EUC_SIM`: `SS2`/`SS3` leads are malformed.
    EucSim,
}

/// `SS2`, `SS3`.
const SS2: usize = 0x8e;
const SS3: usize = 0x8f;

/// A `DoubleByte.Decoder` (or its `DBCSONLY`/`EUC_SIM` subclass).
#[derive(Clone, Debug)]
pub(crate) struct DoubleByte {
    tables: Tables,
    variant: Variant,
}

impl DoubleByte {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str, variant: Variant) -> Self {
        Self {
            tables: Tables::load(prefix),
            variant,
        }
    }

    /// `crMalformedOrUnderFlow(b)`.
    fn malformed_or_underflow(&self, byte: usize) -> CoderResult {
        if self.variant == Variant::EucSim && (byte == SS2 || byte == SS3) {
            return CoderResult::Malformed(1);
        }
        CoderResult::Underflow
    }

    /// `crMalformedOrUnmappable(b1, b2)`.
    fn malformed_or_unmappable(&self, b1: usize, b2: usize) -> CoderResult {
        match self.variant {
            Variant::Plain => {
                if self.tables.is_unmappable_row(b1)
                    || !self.tables.is_unmappable_row(b2)
                    || self.tables.decode_single(b2) != UNMAPPABLE
                {
                    CoderResult::Malformed(1)
                } else {
                    CoderResult::Unmappable(2)
                }
            }
            Variant::DbcsOnly => CoderResult::Unmappable(2),
            Variant::EucSim => {
                if b1 == SS2 || b1 == SS3 {
                    CoderResult::Malformed(1)
                } else {
                    CoderResult::Unmappable(2)
                }
            }
        }
    }
}

impl DecodeLoop for DoubleByte {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit && dst.position < dst.limit {
            let b1 = usize::from(src.array[src.position]);
            let mut unit = self.tables.decode_single(b1);
            let mut size = 1;
            if unit == UNMAPPABLE {
                if src.limit - src.position < 2 {
                    return self.malformed_or_underflow(b1);
                }
                let b2 = usize::from(src.array[src.position + 1]);
                unit = self.tables.lookup(b1, b2);
                if unit == UNMAPPABLE {
                    return self.malformed_or_unmappable(b1, b2);
                }
                size = 2;
            }
            dst.put(unit);
            src.position += size;
        }
        if src.position >= src.limit {
            CoderResult::Underflow
        } else {
            CoderResult::Overflow
        }
    }
}

/// `DoubleByte.Decoder_EBCDIC`: single bytes until `SO`, pairs until `SI`.
#[derive(Clone, Debug)]
pub(crate) struct Ebcdic {
    tables: Tables,
    double: bool,
}

/// Shift out, shift in.
const SO: u8 = 0x0e;
const SI: u8 = 0x0f;

impl Ebcdic {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        Self {
            tables: Tables::load(prefix),
            double: false,
        }
    }

    /// `isDoubleByte(b1, b2)`: the pair is in the DBCS range, so an
    /// unmapped one is unmappable rather than malformed.
    fn is_double_byte(b1: usize, b2: usize) -> bool {
        ((0x41..=0xfe).contains(&b1) && (0x41..=0xfe).contains(&b2)) || (b1 == 0x40 && b2 == 0x40)
    }
}

impl DecodeLoop for Ebcdic {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        while src.position < src.limit {
            let byte = src.array[src.position];
            let mut size = 1;
            if byte == SO {
                if self.double {
                    return CoderResult::Malformed(1);
                }
                self.double = true;
            } else if byte == SI {
                if !self.double {
                    return CoderResult::Malformed(1);
                }
                self.double = false;
            } else {
                let b1 = usize::from(byte);
                let unit = if self.double {
                    if src.limit - src.position < 2 {
                        return CoderResult::Underflow;
                    }
                    let b2 = usize::from(src.array[src.position + 1]);
                    let unit = self.tables.lookup(b1, b2);
                    if unit == UNMAPPABLE {
                        if !Self::is_double_byte(b1, b2) {
                            return CoderResult::Malformed(2);
                        }
                        return CoderResult::Unmappable(2);
                    }
                    size = 2;
                    unit
                } else {
                    let unit = self.tables.decode_single(b1);
                    if unit == UNMAPPABLE {
                        return CoderResult::Unmappable(1);
                    }
                    unit
                };
                if dst.remaining() < 1 {
                    return CoderResult::Overflow;
                }
                dst.put(unit);
            }
            src.position += size;
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.double = false;
    }
}
