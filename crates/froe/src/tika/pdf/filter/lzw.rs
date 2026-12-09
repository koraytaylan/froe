//! `LZWFilter.doLZWDecode` (`PDFBox` 2.0.35): codes read most significant
//! bit first as `MemoryCacheImageInputStream.readBits` does, a code table
//! that grows without bound (the chunk stays 12 bits past 2048 entries),
//! and an `EOFException` — the input ending or an invalid code — that ends
//! decoding quietly with the output so far.

use super::predictor::Sink;
use crate::tika::pdf::cos::PdfResult;

/// `CLEAR_TABLE`.
const CLEAR_TABLE: u32 = 256;
/// `EOD`.
const END_OF_DATA: u32 = 257;
/// Codes are at most 12 bits, so entries from here on are never read;
/// only their count matters.
const ADDRESSABLE: usize = 4096;

/// `calculateChunk(tabSize, earlyChange)`.
fn chunk_for(table_size: usize, early_change: bool) -> usize {
    match table_size + usize::from(early_change) {
        2048.. => 12,
        1024.. => 11,
        512.. => 10,
        _ => 9,
    }
}

/// The code table: the addressable entries and the logical size.
struct CodeTable {
    /// Entries 0–4095 (256 and 257 are empty placeholders).
    entries: Vec<Vec<u8>>,
    /// `codeTable.size()`.
    size: usize,
}

impl CodeTable {
    /// `createCodeTable()`.
    fn new() -> Self {
        let mut entries: Vec<Vec<u8>> = (0..=255_u8).map(|byte| vec![byte]).collect();
        entries.push(Vec::new());
        entries.push(Vec::new());
        Self { entries, size: 258 }
    }

    /// `codeTable.add(entry)`.
    fn add(&mut self, entry: Vec<u8>) {
        if self.size < ADDRESSABLE {
            self.entries.push(entry);
        }
        self.size += 1;
    }
}

/// `readBits(count)`: `None` at the end of the input (`EOFException`).
fn read_bits(encoded: &[u8], position: &mut usize, count: usize) -> Option<u32> {
    if *position + count > encoded.len() * 8 {
        return None;
    }
    let mut value = 0_u32;
    for bit in *position..*position + count {
        value = (value << 1) | u32::from((encoded[bit / 8] >> (7 - bit % 8)) & 1);
    }
    *position += count;
    Some(value)
}

/// `doLZWDecode(encoded, decoded, earlyChange)`, then `decoded.flush()`.
pub(super) fn decode(encoded: &[u8], sink: &mut Sink, early_change: bool) -> PdfResult<()> {
    let mut table = CodeTable::new();
    let mut chunk = 9;
    let mut position = 0;
    let mut previous: Option<Vec<u8>> = None;
    while let Some(code) = read_bits(encoded, &mut position, chunk) {
        if code == END_OF_DATA {
            break;
        }
        if code == CLEAR_TABLE {
            chunk = 9;
            table = CodeTable::new();
            previous = None;
            continue;
        }
        let code = usize::try_from(code).unwrap_or(usize::MAX);
        let current = if code < table.size {
            let current = table.entries[code].clone();
            sink.write(&current)?;
            if let Some(previous) = &previous {
                let mut entry = previous.clone();
                entry.push(current[0]);
                table.add(entry);
            }
            current
        } else if let Some(previous) = previous.as_ref().filter(|_| code == table.size) {
            // KwKwK
            let mut current = previous.clone();
            current.push(previous[0]);
            sink.write(&current)?;
            table.add(current.clone());
            current
        } else {
            // "Invalid LZW code": an EOFException, caught like the end.
            break;
        };
        previous = Some(current);
        chunk = chunk_for(table.size, early_change);
    }
    sink.flush()
}
