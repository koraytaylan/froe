//! zlib 1.3.1's `inftrees.c`: the decoding tables `inflate` and
//! `inflate_fast` look codes up in.
//!
//! `inflate_table` turns a set of code lengths into a root table of `bits`
//! index bits whose entries either decode a symbol, mark an invalid code,
//! or point to a second-level table for the codes longer than the root.
//! The tables, their sizes and their invalid-code markers are exactly
//! zlib's, since `inflate` reads entries an incomplete code leaves.

use std::sync::OnceLock;

/// zlib's `code`: one table entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Code {
    /// `op`: 0 a literal, 16+extra a length or distance base, 32+64 the
    /// end of block, 64 an invalid code, otherwise a sub-table's index bits.
    pub(super) op: u8,
    /// Bits this entry consumes.
    pub(super) bits: u8,
    /// The literal, base value, or sub-table offset.
    pub(super) val: u16,
}

/// Which table `inflate_table` builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CodeType {
    /// The code-length code.
    Codes,
    /// Literal/length codes.
    Lens,
    /// Distance codes.
    Dists,
}

/// `MAXBITS`.
const MAXBITS: usize = 15;
/// `ENOUGH_LENS`.
const ENOUGH_LENS: u32 = 852;
/// `ENOUGH_DISTS`.
const ENOUGH_DISTS: u32 = 592;
/// `ENOUGH`: the space one dynamic block's tables take at most.
pub(super) const ENOUGH: usize = (ENOUGH_LENS + ENOUGH_DISTS) as usize;

/// Length codes 257..285 base.
const LBASE: [u16; 31] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258, 0, 0,
];
/// Length codes 257..285 extra (the op values, 16 + extra bits).
const LEXT: [u16; 31] = [
    16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 18, 18, 18, 18, 19, 19, 19, 19, 20, 20, 20, 20,
    21, 21, 21, 21, 16, 203, 77,
];
/// Distance codes 0..29 base.
const DBASE: [u16; 32] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577, 0, 0,
];
/// Distance codes 0..29 extra.
const DEXT: [u16; 32] = [
    16, 16, 16, 16, 17, 17, 18, 18, 19, 19, 20, 20, 21, 21, 22, 22, 23, 23, 24, 24, 25, 25, 26, 26,
    27, 27, 28, 28, 29, 29, 64, 64,
];

/// `inflate_table(type, lens, codes, &next, &bits, work)`: builds the
/// table for `lens` into `table` from `*next`, advancing `*next` past the
/// entries used and setting `*bits` to the root table's index bits.
/// `Err(())` is zlib's non-zero return: an over-subscribed or incomplete
/// set of lengths, or (never for valid deflate limits) too little space.
pub(super) fn inflate_table(
    kind: CodeType,
    lens: &[u16],
    table: &mut [Code],
    next: &mut usize,
    bits: &mut u32,
    work: &mut [u16],
) -> Result<(), ()> {
    let codes = lens.len();
    let mut count = [0u16; MAXBITS + 1];
    let mut offs = [0u16; MAXBITS + 1];
    for &len in lens {
        count[usize::from(len)] += 1;
    }
    let mut root = *bits;
    let mut max = MAXBITS;
    while max >= 1 && count[max] == 0 {
        max -= 1;
    }
    if root > max as u32 {
        root = max as u32;
    }
    if max == 0 {
        // No symbols: a table that forces an error when used.
        let invalid = Code {
            op: 64,
            bits: 1,
            val: 0,
        };
        table[*next] = invalid;
        table[*next + 1] = invalid;
        *next += 2;
        *bits = 1;
        return Ok(());
    }
    let mut min = 1;
    while min < max && count[min] == 0 {
        min += 1;
    }
    if root < min as u32 {
        root = min as u32;
    }
    // Over-subscribed or incomplete.
    let mut left: i32 = 1;
    for &length_count in &count[1..=MAXBITS] {
        left <<= 1;
        left -= i32::from(length_count);
        if left < 0 {
            return Err(());
        }
    }
    if left > 0 && (kind == CodeType::Codes || max != 1) {
        return Err(());
    }
    for len in 1..MAXBITS {
        offs[len + 1] = offs[len] + count[len];
    }
    for (sym, &len) in lens.iter().enumerate().take(codes) {
        if len != 0 {
            work[usize::from(offs[usize::from(len)])] = sym as u16;
            offs[usize::from(len)] += 1;
        }
    }
    let (base, extra, matched): (&[u16], &[u16], u32) = match kind {
        CodeType::Codes => (&[], &[], 20),
        CodeType::Lens => (&LBASE, &LEXT, 257),
        CodeType::Dists => (&DBASE, &DEXT, 0),
    };
    Builder {
        kind,
        lens,
        work,
        base,
        extra,
        matched,
        root,
        max: max as u32,
        count,
    }
    .fill(table, next, min as u32)?;
    *bits = root;
    Ok(())
}

/// The table-filling loop of `inflate_table`.
struct Builder<'a> {
    kind: CodeType,
    lens: &'a [u16],
    work: &'a [u16],
    base: &'a [u16],
    extra: &'a [u16],
    matched: u32,
    root: u32,
    max: u32,
    count: [u16; MAXBITS + 1],
}

impl Builder<'_> {
    /// `false` when `used` exceeds the space zlib reserves for the type.
    fn fits(&self, used: u32) -> bool {
        !((self.kind == CodeType::Lens && used > ENOUGH_LENS)
            || (self.kind == CodeType::Dists && used > ENOUGH_DISTS))
    }

    /// The entry for the symbol `work[sym]`, `len - drop` bits long.
    fn entry(&self, symbol: u16, bits: u32) -> Code {
        let symbol32 = u32::from(symbol);
        if symbol32 + 1 < self.matched {
            Code {
                op: 0,
                bits: bits as u8,
                val: symbol,
            }
        } else if symbol32 >= self.matched {
            let index = (symbol32 - self.matched) as usize;
            Code {
                op: self.extra[index] as u8,
                bits: bits as u8,
                val: self.base[index],
            }
        } else {
            // End of block.
            Code {
                op: 32 + 64,
                bits: bits as u8,
                val: 0,
            }
        }
    }

    fn fill(mut self, table: &mut [Code], next_out: &mut usize, min: u32) -> Result<(), ()> {
        let start = *next_out;
        let root = self.root;
        let mut huff: u32 = 0;
        let mut sym: usize = 0;
        let mut len = min;
        let mut next = start;
        let mut curr = root;
        let mut drop = 0u32;
        let mut low = u32::MAX;
        let mut used = 1u32 << root;
        let mask = used - 1;
        if !self.fits(used) {
            return Err(());
        }
        loop {
            let here = self.entry(self.work[sym], len - drop);
            let incr = 1u32 << (len - drop);
            let mut fill = 1u32 << curr;
            let table_size = fill;
            loop {
                fill -= incr;
                table[next + ((huff >> drop) + fill) as usize] = here;
                if fill == 0 {
                    break;
                }
            }
            // Backwards increment of the len-bit code huff.
            let mut incr = 1u32 << (len - 1);
            while huff & incr != 0 {
                incr >>= 1;
            }
            if incr == 0 {
                huff = 0;
            } else {
                huff &= incr - 1;
                huff += incr;
            }
            sym += 1;
            self.count[len as usize] -= 1;
            if self.count[len as usize] == 0 {
                if len == self.max {
                    break;
                }
                len = u32::from(self.lens[usize::from(self.work[sym])]);
            }
            if len > root && (huff & mask) != low {
                if drop == 0 {
                    drop = root;
                }
                next += table_size as usize;
                curr = len - drop;
                let mut left: i32 = 1 << curr;
                while curr + drop < self.max {
                    left -= i32::from(self.count[(curr + drop) as usize]);
                    if left <= 0 {
                        break;
                    }
                    curr += 1;
                    left <<= 1;
                }
                used += 1u32 << curr;
                if !self.fits(used) {
                    return Err(());
                }
                low = huff & mask;
                table[start + low as usize] = Code {
                    op: curr as u8,
                    bits: root as u8,
                    val: (next - start) as u16,
                };
            }
        }
        if huff != 0 {
            table[next + huff as usize] = Code {
                op: 64,
                bits: (len - drop) as u8,
                val: 0,
            };
        }
        *next_out = start + used as usize;
        Ok(())
    }
}

/// zlib's fixed tables (`inffixed.h`, which `makefixed` built with this
/// very `inflate_table`): 512 literal/length entries then 32 distance
/// entries.
pub(super) fn fixed_tables() -> &'static [Code; 544] {
    static FIXED: OnceLock<[Code; 544]> = OnceLock::new();
    FIXED.get_or_init(|| {
        let mut table = [Code::default(); 544];
        let mut lens = [0u16; 320];
        let mut work = [0u16; 288];
        for (sym, len) in lens.iter_mut().enumerate().take(288) {
            *len = match sym {
                144..256 => 9,
                256..280 => 7,
                _ => 8,
            };
        }
        let mut next = 0;
        let mut bits = 9;
        let built = inflate_table(
            CodeType::Lens,
            &lens[..288],
            &mut table,
            &mut next,
            &mut bits,
            &mut work,
        );
        debug_assert!(built.is_ok() && next == 512);
        let dist_lens = [5u16; 32];
        let mut bits = 5;
        let built = inflate_table(
            CodeType::Dists,
            &dist_lens,
            &mut table,
            &mut next,
            &mut bits,
            &mut work,
        );
        debug_assert!(built.is_ok() && next == 544);
        table
    })
}
