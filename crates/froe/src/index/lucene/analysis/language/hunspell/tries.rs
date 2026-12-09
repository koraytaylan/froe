//! The image JVM's charsets as byte tries, one per decoder state: every
//! single-byte charset, the stateless multi-byte ones (`Big5`, `GBK`,
//! `GB18030`, `EUC-JP`, `Shift_JIS`, the IBM double-byte code pages,
//! `CESU-8`, …)
//! and the stateful ones whose state is a few fields (the ISO-2022
//! family, the EBCDIC shift-out/shift-in code pages, ISCII).
//!
//! `data/charset-tries.bin` was written by
//! `tests/fixtures/lucene-language/hunspell/CharsetTries.java` (in the
//! image) and `pack_charsets.py`, whose docstring is the format. A
//! charset's decoder, from a fresh `newDecoder()`, reads one byte
//! sequence after another, starting in the state a fresh decoder is in:
//! each byte either fails (the decoder reports), leads on to a further row
//! of the state's trie, or completes a sequence — emitting characters
//! (maybe none) and staying or moving to another state. A sequence the
//! decoder is in at end of input fails too, as `decode(…, endOfInput =
//! true)` reports what it holds back; a state's pending output is not
//! flushed, as `StreamDecoder` never calls `flush`. GB18030's
//! four-byte region, `[81–FE][30–39][81–FE][30–39]`, is a list of runs over
//! its linear index rather than rows.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// One byte's outcome in a row.
#[derive(Clone, Copy, Debug)]
enum Entry {
    Error,
    Child(u32),
    Char(u16),
    /// Several characters: a range of [`Blob::multiple`].
    Several(u32, u8),
    /// GB18030's four-byte region.
    FourByte,
    /// Several characters (maybe none), then another state.
    Move(u16, u32, u8),
}

/// The decoded rows of one charset, built on first use.
#[derive(Debug)]
pub(super) struct Trie {
    rows: HashMap<u32, Box<[Entry; 256]>>,
    /// The root row of each state; state 0 is the initial one.
    roots: Vec<u32>,
    multiple: Vec<u16>,
    /// `(start, length, first code point)` over the four-byte index.
    runs: Vec<(u32, u32, u32)>,
}

/// The packed file, its row offsets and its charsets.
struct Blob {
    bytes: &'static [u8],
    offsets: Vec<usize>,
    row_area: usize,
    charsets: HashMap<String, Entries>,
}

/// A charset's state roots and its four-byte runs.
type Entries = (Vec<u32>, Vec<(u32, u32, u32)>);

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn blob() -> &'static Blob {
    static BLOB: OnceLock<Blob> = OnceLock::new();
    BLOB.get_or_init(|| {
        let bytes: &'static [u8] = include_bytes!("data/charset-tries.bin");
        assert_eq!(&bytes[..8], b"FROETRIE", "the charset tries");
        let row_count = u32_at(bytes, 8) as usize;
        let charset_count = u32_at(bytes, 12) as usize;
        let mut at = 16;
        let offsets = (0..row_count)
            .map(|row| u32_at(bytes, at + row * 4) as usize)
            .collect();
        at += row_count * 4;
        let mut charsets = HashMap::new();
        for _ in 0..charset_count {
            let length = usize::from(bytes[at]);
            let name = String::from_utf8_lossy(&bytes[at + 1..at + 1 + length]).into_owned();
            at += 1 + length;
            let state_count = u32_at(bytes, at) as usize;
            let roots = (0..state_count)
                .map(|state| u32_at(bytes, at + 4 + state * 4))
                .collect();
            at += 4 + state_count * 4;
            let run_count = u32_at(bytes, at) as usize;
            at += 4;
            let runs = (0..run_count)
                .map(|run| {
                    let base = at + run * 12;
                    (
                        u32_at(bytes, base),
                        u32_at(bytes, base + 4),
                        u32_at(bytes, base + 8),
                    )
                })
                .collect();
            at += run_count * 12;
            charsets.insert(name, (roots, runs));
        }
        Blob {
            bytes,
            offsets,
            row_area: at,
            charsets,
        }
    })
}

/// The trie of a charset by its canonical name, if it has one.
pub(super) fn for_charset(name: &str) -> Option<Arc<Trie>> {
    static TRIES: OnceLock<Mutex<HashMap<String, Arc<Trie>>>> = OnceLock::new();
    let blob = blob();
    let (roots, runs) = blob.charsets.get(name)?;
    let mut tries = TRIES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let trie = tries.entry(name.to_owned()).or_insert_with(|| {
        let mut trie = Trie {
            rows: HashMap::new(),
            roots: roots.clone(),
            multiple: Vec::new(),
            runs: runs.clone(),
        };
        for &root in roots {
            trie.load(blob, root);
        }
        Arc::new(trie)
    });
    Some(Arc::clone(trie))
}

/// Whether the file holds a trie for this canonical name.
#[cfg(test)]
pub(super) fn has_charset(name: &str) -> bool {
    blob().charsets.contains_key(name)
}

impl Trie {
    /// Decodes a row and, depth first, every row below it.
    fn load(&mut self, blob: &Blob, row: u32) {
        if self.rows.contains_key(&row) {
            return;
        }
        let bytes = blob.bytes;
        let mut at = blob.row_area + blob.offsets[row as usize];
        let mut entries = Box::new([Entry::Error; 256]);
        let mut byte = 0;
        while byte < 256 {
            let kind = bytes[at];
            let count = usize::from(bytes[at + 1]) + 1;
            at += 2;
            for slot in 0..count {
                entries[byte + slot] = match kind {
                    0 => Entry::Error,
                    1 => Entry::Child(u32_at(bytes, at + slot * 4)),
                    2 => Entry::Char(u16_at(bytes, at + slot * 2)),
                    3 => Entry::Char(u16_at(bytes, at) + slot as u16),
                    4 => {
                        let (start, length) = self.units(bytes, at);
                        Entry::Several(start, length)
                    }
                    6 => {
                        let (start, length) = self.units(bytes, at + 2);
                        Entry::Move(u16_at(bytes, at), start, length)
                    }
                    _ => Entry::FourByte,
                };
            }
            at += match kind {
                1 => count * 4,
                2 => count * 2,
                3 => 2,
                4 => 1 + usize::from(bytes[at]) * 2,
                6 => 3 + usize::from(bytes[at + 2]) * 2,
                _ => 0,
            };
            byte += count;
        }
        let children: Vec<u32> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Child(child) => Some(*child),
                _ => None,
            })
            .collect();
        self.rows.insert(row, entries);
        for child in children {
            self.load(blob, child);
        }
    }

    /// Copies `u8 n, n x u16` at `at` into [`Trie::multiple`].
    fn units(&mut self, bytes: &[u8], at: usize) -> (u32, u8) {
        let length = bytes[at];
        let start = self.multiple.len() as u32;
        self.multiple
            .extend((0..usize::from(length)).map(|unit| u16_at(bytes, at + 1 + unit * 2)));
        (start, length)
    }

    /// The whole stream, or `None` where Java's reader would throw.
    pub(super) fn decode(&self, bytes: &[u8]) -> Option<Vec<u16>> {
        let (consumed, units) = self.decode_loop(bytes)?;
        (consumed == bytes.len()).then_some(units)
    }

    /// One `decodeLoop` of a fresh decoder over `bytes`: `None` where it
    /// reports an error; otherwise how many bytes it consumed — all but a
    /// sequence the end cuts short, which it leaves for more input — and
    /// the characters.
    pub(super) fn decode_loop(&self, bytes: &[u8]) -> Option<(usize, Vec<u16>)> {
        let mut units = Vec::with_capacity(bytes.len());
        let mut start = 0;
        let mut state = 0;
        'sequences: while start < bytes.len() {
            let mut row = self.roots[state];
            let mut at = start;
            loop {
                let Some(&byte) = bytes.get(at) else {
                    break 'sequences;
                };
                match self.rows[&row][usize::from(byte)] {
                    Entry::Error => return None,
                    Entry::Child(child) => {
                        row = child;
                        at += 1;
                    }
                    Entry::Char(unit) => {
                        units.push(unit);
                        start = at + 1;
                        break;
                    }
                    Entry::Several(first, length) => {
                        let first = first as usize;
                        units.extend_from_slice(&self.multiple[first..first + usize::from(length)]);
                        start = at + 1;
                        break;
                    }
                    Entry::Move(next, first, length) => {
                        let first = first as usize;
                        units.extend_from_slice(&self.multiple[first..first + usize::from(length)]);
                        state = usize::from(next);
                        start = at + 1;
                        break;
                    }
                    Entry::FourByte => {
                        let Some(sequence) = bytes.get(start..start + 4) else {
                            break 'sequences;
                        };
                        let point = self.four_byte(sequence)?;
                        crate::index::lucene::analysis::language::words::push_code_point(
                            &mut units, point,
                        );
                        start += 4;
                        break;
                    }
                }
            }
        }
        Some((start, units))
    }

    /// GB18030's four-byte region: the code point of a sequence, by the
    /// run that holds its linear index.
    fn four_byte(&self, sequence: &[u8]) -> Option<u32> {
        let [first, second, third, fourth] = [sequence[0], sequence[1], sequence[2], sequence[3]];
        if !(0x81..=0xfe).contains(&third) || !(0x30..=0x39).contains(&fourth) {
            return None;
        }
        let index = ((u32::from(first) - 0x81) * 10 + u32::from(second) - 0x30) * 1260
            + (u32::from(third) - 0x81) * 10
            + u32::from(fourth)
            - 0x30;
        let run = self.runs.partition_point(|&(start, _, _)| start <= index);
        let &(start, length, point) = self.runs.get(run.checked_sub(1)?)?;
        (index < start + length).then_some(point + index - start)
    }
}
