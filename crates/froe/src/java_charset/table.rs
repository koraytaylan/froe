//! Single-byte charsets (spec §2.3.1–2.3.3): every byte is one unit, or
//! malformed or unmappable input of length 1, with no state.
//!
//! The tables are `data/single-byte.tsv`, the `single-byte` run of
//! `CharsetTablesProbe.java`: for every charset of the image, each byte
//! decoded alone by a reporting decoder, kept for the charsets whose every
//! byte pair and a random sample of longer inputs decode to the
//! concatenation of their bytes' results (the probe's test of
//! statelessness). US-ASCII and ISO-8859-1 are among them.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::sync::LazyLock;

use super::CoderResult;
use super::decoder::DecodeLoop;

const TABLES: &str = include_str!("data/single-byte.tsv");

/// What one byte decodes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    Unit(u16),
    Malformed,
    Unmappable,
}

/// The parsed tables, by canonical name.
static PARSED: LazyLock<Vec<(&'static str, [Cell; 256])>> = LazyLock::new(|| {
    let mut tables = Vec::new();
    for line in TABLES.lines() {
        let mut fields = line.split('\t');
        let (Some(id), Some(_), Some(tokens)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(name) = id.strip_prefix("table/") else {
            continue;
        };
        let mut cells = [Cell::Malformed; 256];
        let mut count = 0;
        for (cell, token) in cells.iter_mut().zip(tokens.split(' ')) {
            *cell = match token {
                "M" => Cell::Malformed,
                "U" => Cell::Unmappable,
                hex => Cell::Unit(
                    u16::from_str_radix(hex, 16)
                        .unwrap_or_else(|_| panic!("single-byte table {name}: token {hex}")),
                ),
            };
            count += 1;
        }
        assert_eq!(count, 256, "single-byte table {name}");
        tables.push((name, cells));
    }
    tables
});

/// The index of the table of the charset `name`, if it is single-byte.
pub(super) fn index_of(name: &str) -> Option<usize> {
    PARSED.iter().position(|(table, _)| *table == name)
}

/// A single-byte decoder.
pub(super) struct Table(&'static [Cell; 256]);

impl Table {
    pub(super) fn get(index: usize) -> Self {
        Self(&PARSED[index].1)
    }
}

impl DecodeLoop for Table {
    fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
    ) -> CoderResult {
        while let Some(&byte) = input.get(*read) {
            // A full output stops before the next byte, even a malformed or
            // unmappable one (probed through reporting reads).
            if *written == output.len() {
                return CoderResult::Overflow;
            }
            match self.0[usize::from(byte)] {
                Cell::Unit(unit) => {
                    output[*written] = unit;
                    *written += 1;
                    *read += 1;
                }
                Cell::Malformed => return CoderResult::Malformed(1),
                Cell::Unmappable => return CoderResult::Unmappable(1),
            }
        }
        CoderResult::Underflow
    }
}
