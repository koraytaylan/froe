//! Reading the language-analysis fixtures, whose data files `compact.py`
//! bundles into one zlib-compressed `data.z` per directory.
//!
//! A small RFC 1950/1951 decoder: the crate has no inflater and takes no
//! dependency for its tests. Shared by the integration tests and, through
//! `#[path]`, by the crate's own unit tests.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The fixture tree.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lucene-language")
}

/// One directory's `data.z`, unpacked: relative path to bytes.
type Bundle = HashMap<String, Vec<u8>>;

/// The `data.z` of a top-level fixture directory, inflated once.
fn bundle(directory: &str) -> Option<Arc<Bundle>> {
    static BUNDLES: OnceLock<Mutex<HashMap<String, Option<Arc<Bundle>>>>> = OnceLock::new();
    let mut bundles = BUNDLES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    bundles
        .entry(directory.to_owned())
        .or_insert_with(|| {
            let packed = std::fs::read(root().join(directory).join("data.z")).ok()?;
            let archive =
                zlib(&packed).unwrap_or_else(|error| panic!("inflate {directory}/data.z: {error}"));
            let mut files = HashMap::new();
            let mut at = 0;
            while at < archive.len() {
                let newline = at
                    + archive[at..]
                        .iter()
                        .position(|&byte| byte == b'\n')
                        .expect("an entry header");
                let header = std::str::from_utf8(&archive[at..newline]).expect("a UTF-8 header");
                let (name, length) = header.split_once('\t').expect("name and length");
                let length: usize = length.parse().expect("a length");
                let start = newline + 1;
                files.insert(name.to_owned(), archive[start..start + length].to_vec());
                at = start + length;
            }
            Some(Arc::new(files))
        })
        .clone()
}

/// A fixture's bytes by its path under the tree: the file itself, or its
/// entry in its top-level directory's `data.z`.
pub(crate) fn fixture_bytes(relative: &str) -> Option<Vec<u8>> {
    if let Ok(bytes) = std::fs::read(root().join(relative)) {
        return Some(bytes);
    }
    let (directory, rest) = relative.split_once('/')?;
    bundle(directory)?.get(rest).cloned()
}

/// A fixture's text (UTF-8); it must exist.
pub(crate) fn fixture_text(relative: &str) -> String {
    let bytes = fixture_bytes(relative).unwrap_or_else(|| panic!("no fixture {relative}"));
    String::from_utf8(bytes).unwrap_or_else(|_| panic!("{relative} is not UTF-8"))
}

/// The data files directly in a top-level fixture directory, by name.
pub(crate) fn fixture_names(directory: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root().join(directory))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    if let Some(bundle) = bundle(directory) {
        names.extend(bundle.keys().filter(|name| !name.contains('/')).cloned());
    }
    names.sort();
    names
}

/// Inflates a zlib stream and checks its Adler-32.
fn zlib(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 6
        || data[0] & 0x0f != 8
        || (u16::from(data[0]) << 8 | u16::from(data[1])) % 31 != 0
    {
        return Err("not a zlib stream".into());
    }
    let mut bits = Bits {
        data: &data[2..],
        at: 0,
        bit: 0,
    };
    let out = inflate(&mut bits)?;
    let tail = &data[data.len() - 4..];
    let expected = u32::from_be_bytes([tail[0], tail[1], tail[2], tail[3]]);
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &out {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    if (b << 16 | a) != expected {
        return Err("Adler-32 mismatch".into());
    }
    Ok(out)
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    bit: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, String> {
        let byte = *self.data.get(self.at).ok_or("truncated")?;
        let value = u32::from(byte >> self.bit) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.at += 1;
        }
        Ok(value)
    }

    fn bits(&mut self, count: u32) -> Result<u32, String> {
        let mut value = 0;
        for shift in 0..count {
            value |= self.bit()? << shift;
        }
        Ok(value)
    }
}

/// A canonical Huffman code: symbol counts per length and symbols in order.
struct Code {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Self {
        let mut counts = [0u16; 16];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for length in 1..16 {
            offsets[length] = offsets[length - 1] + counts[length - 1];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                symbols[usize::from(offsets[usize::from(length)])] = symbol as u16;
                offsets[usize::from(length)] += 1;
            }
        }
        Self { counts, symbols }
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<u16, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for length in 1..16 {
            code |= bits.bit()? as i32;
            let count = i32::from(self.counts[length]);
            if code - count < first {
                return Ok(self.symbols[(index + code - first) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("bad Huffman code".into())
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn inflate(bits: &mut Bits<'_>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let last = bits.bit()?;
        match bits.bits(2)? {
            0 => {
                if bits.bit != 0 {
                    bits.bit = 0;
                    bits.at += 1;
                }
                let header = bits.data.get(bits.at..bits.at + 4).ok_or("truncated")?;
                let length = usize::from(u16::from_le_bytes([header[0], header[1]]));
                bits.at += 4;
                let stored = bits
                    .data
                    .get(bits.at..bits.at + length)
                    .ok_or("truncated")?;
                out.extend_from_slice(stored);
                bits.at += length;
            }
            1 => {
                let mut lengths = [0u8; 288];
                lengths[..144].fill(8);
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                lengths[280..].fill(8);
                let literals = Code::new(&lengths);
                let distances = Code::new(&[5u8; 30]);
                block(bits, &literals, &distances, &mut out)?;
            }
            2 => {
                let (literals, distances) = dynamic(bits)?;
                block(bits, &literals, &distances, &mut out)?;
            }
            _ => return Err("bad block type".into()),
        }
        if last == 1 {
            break;
        }
    }
    if bits.bit != 0 {
        bits.at += 1;
    }
    Ok(out)
}

fn dynamic(bits: &mut Bits<'_>) -> Result<(Code, Code), String> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let literal_count = bits.bits(5)? as usize + 257;
    let distance_count = bits.bits(5)? as usize + 1;
    let code_count = bits.bits(4)? as usize + 4;
    let mut code_lengths = [0u8; 19];
    for &index in &ORDER[..code_count] {
        code_lengths[index] = bits.bits(3)? as u8;
    }
    let lengths_code = Code::new(&code_lengths);
    let mut lengths = Vec::with_capacity(literal_count + distance_count);
    while lengths.len() < literal_count + distance_count {
        let symbol = lengths_code.decode(bits)?;
        let (value, repeat) = match symbol {
            0..=15 => (symbol as u8, 1),
            16 => (
                *lengths.last().ok_or("repeat with nothing")?,
                3 + bits.bits(2)?,
            ),
            17 => (0, 3 + bits.bits(3)?),
            _ => (0, 11 + bits.bits(7)?),
        };
        lengths.extend(std::iter::repeat_n(value, repeat as usize));
    }
    if lengths.len() != literal_count + distance_count {
        return Err("code lengths overrun".into());
    }
    Ok((
        Code::new(&lengths[..literal_count]),
        Code::new(&lengths[literal_count..]),
    ))
}

fn block(
    bits: &mut Bits<'_>,
    literals: &Code,
    distances: &Code,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    loop {
        let symbol = literals.decode(bits)?;
        match symbol {
            0..=255 => out.push(symbol as u8),
            256 => return Ok(()),
            _ => {
                let index = usize::from(symbol - 257);
                let length = usize::from(*LENGTH_BASE.get(index).ok_or("bad length")?)
                    + bits.bits(u32::from(LENGTH_EXTRA[index]))? as usize;
                let index = usize::from(distances.decode(bits)?);
                let distance = usize::from(*DISTANCE_BASE.get(index).ok_or("bad distance")?)
                    + bits.bits(u32::from(DISTANCE_EXTRA[index]))? as usize;
                let start = out.len().checked_sub(distance).ok_or("distance too far")?;
                for at in start..start + length {
                    out.push(out[at]);
                }
            }
        }
    }
}
