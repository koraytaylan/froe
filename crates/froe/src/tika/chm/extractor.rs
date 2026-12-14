//! `new ChmExtractor(stream)` (`chm.core.ChmExtractor`) over the whole
//! input: whether it throws, and what — all `ChmParser` does before
//! `new HtmlParser()` throws `NoClassDefFoundError`.
//!
//! The constructor parses the ITSF and ITSP headers
//! (`accessor.ChmItsfHeader`, `ChmItspHeader`), walks the PMGL directory
//! chunks (`ChmDirectoryListingSet`), and parses the LZXC control data
//! (`ChmLzxcControlData`) and the reset table (`ChmLzxcResetTable`). Its
//! own failures are `TikaException`s and `ChmParsingException`s; a
//! `ChmParsingException` met in the directory walk only ends the walk. A
//! `RuntimeException` (an index or argument check) reaches
//! `CompositeParser`, which rethrows it as `TikaException: Unexpected
//! RuntimeException from` the parser — whose `toString()` carries the
//! JVM's identity hash.
//!
//! Every value is read as Java reads it: `int` arithmetic wraps, a
//! `long` cast to `int` keeps its low 32 bits, and the "unsigned" readers
//! that combine sign-extended bytes keep the sign. No step copies or
//! allocates more than the input holds, so none depends on the heap.

use std::collections::HashSet;

use crate::tika::Undecidable;
use crate::tika::sink::Halt;

/// `TikaException`'s class name.
const TIKA: &str = "org.apache.tika.exception.TikaException";
/// `ChmParsingException`'s class name.
const CHM_PARSING: &str = "org.apache.tika.parser.chm.exception.ChmParsingException";
/// `ChmPmglHeader`'s class name, which its messages start with.
const PMGL_HEADER: &str = "org.apache.tika.parser.chm.accessor.ChmPmglHeader";

/// What the constructor throws.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Thrown {
    /// A `TikaException` with this message.
    Tika(String),
    /// A `ChmParsingException` with this message.
    ChmParsing(&'static str),
    /// A `RuntimeException`, which `CompositeParser` wraps.
    Runtime,
    /// A parse whose outcome depends on the JVM's heap rather than the bytes.
    Undecidable(Undecidable, &'static str),
}

impl Thrown {
    /// The `toString()` of what `AutoDetectParser.parse` throws.
    pub(super) fn describe(&self) -> String {
        match self {
            Self::Tika(message) => format!("{TIKA}: {message}"),
            Self::ChmParsing(message) => format!("{CHM_PARSING}: {message}"),
            Self::Runtime => format!(
                "{TIKA}: Unexpected RuntimeException from {}@<identity hash>",
                super::CLASS
            ),
            Self::Undecidable(_, reason) => (*reason).to_owned(),
        }
    }

    /// Converts the extractor's outcome into a [`Halt`].
    pub(super) fn into_halt(self) -> Halt {
        match self {
            Self::Undecidable(cause, reason) => Halt::undecidable(cause, reason),
            other => Halt::failed(other.describe()),
        }
    }
}

/// A step of the constructor.
type Built<T> = Result<T, Thrown>;

fn tika<T>(message: impl Into<String>) -> Built<T> {
    Err(Thrown::Tika(message.into()))
}

/// `ChmCommons.copyOfRange`: the bytes `from..to` of `data`.
fn copy_of_range(data: &[u8], from: i32, to: i32) -> Built<&[u8]> {
    // `IllegalArgumentException` for a negative bound or `from > to`.
    let (Ok(start), Ok(end)) = (usize::try_from(from), usize::try_from(to)) else {
        return Err(Thrown::Runtime);
    };
    if end < start {
        return Err(Thrown::Runtime);
    }
    if end > data.len() {
        return tika("can't copy beyond array length");
    }
    Ok(&data[start..end])
}

/// The little-endian `int` at `at`, as `(b & 0xff) | … << 24` reads it.
fn int32(data: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// The `int` at `at` as `b0 | b1 << 8 | b2 << 16 | b3 << 24` reads it, each
/// byte sign-extended first.
fn signed_or(data: &[u8], at: usize) -> i32 {
    let byte = |index: usize| i32::from(data[at + index].cast_signed());
    byte(0) | byte(1) << 8 | byte(2) << 16 | byte(3) << 24
}

/// The little-endian `long` at `at` (`new BigInteger(reversed).longValue()`).
fn int64(data: &[u8], at: usize) -> i64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&data[at..at + 8]);
    i64::from_le_bytes(bytes)
}

/// What the ITSF header gives the rest of the constructor.
struct Itsf {
    dir_offset: i64,
    data_offset: i64,
}

/// `ChmItsfHeader.parse` of the first `0x5f` bytes.
fn itsf(data: &[u8]) -> Built<Itsf> {
    let header = copy_of_range(data, 0, 0x5f)?;
    let version = int32(header, 4);
    let header_len = int32(header, 8);
    let dir_offset = int64(header, 72);
    let dir_len = int64(header, 80);
    if &header[..4] != b"ITSF" {
        return tika("seems not valid file");
    }
    match version {
        2 if header_len < 0x58 => return tika("something wrong with header"),
        3 if header_len < 0x60 => return tika("unknown v3 header lenght"),
        2 | 3 => {}
        _ => return Err(Thrown::ChmParsing("unsupported chm format")),
    }
    Ok(Itsf {
        dir_offset,
        data_offset: dir_offset.wrapping_add(dir_len),
    })
}

/// What the ITSP header gives the directory walk.
struct Itsp {
    header_len: i32,
    block_len: i32,
    index_head: i32,
}

/// `ChmItspHeader.parse` of the `0x54` bytes at the ITSF's `dir_offset`.
fn itsp(data: &[u8], itsf: &Itsf) -> Built<Itsp> {
    let from = itsf.dir_offset as i32;
    let header = copy_of_range(data, from, from.wrapping_add(0x54))?;
    let version = int32(header, 4);
    let header_len = int32(header, 8);
    if &header[..4] != b"ITSP" {
        return Err(Thrown::ChmParsing("seems not valid signature"));
    }
    if version != 1 {
        return Err(Thrown::ChmParsing("!=ChmConstants.CHM_VER_1"));
    }
    if header_len != 0x54 {
        return Err(Thrown::ChmParsing("!= ChmConstants.CHM_ITSP_V1_LEN"));
    }
    Ok(Itsp {
        header_len,
        block_len: int32(header, 16),
        index_head: int32(header, 32),
    })
}

/// A `DirectoryListingEntry`.
struct Entry<'a> {
    name: &'a [u8],
    offset: i32,
    length: i32,
}

/// `ChmDirectoryListingSet`: the entries, and the first whose name holds
/// `ControlData` and `ResetTable`.
#[derive(Default)]
struct Listing<'a> {
    entries: Vec<Entry<'a>>,
    control_data: Option<usize>,
    reset_table: Option<usize>,
}

/// Maximum cumulative directory entries held across PMGL chunks in [`Listing::walk`].
const MAX_LISTING_ENTRIES: usize = 500_000;
/// Maximum cumulative PMGL chunk bytes walked in [`Listing::walk`].
const MAX_LISTING_BYTES: usize = 64 << 20;

impl<'a> Listing<'a> {
    /// `enumerateChmDirectoryListingList`: the PMGL chain from the ITSP's
    /// `index_head`, ending at a negative block number, at a block seen
    /// before, or at a `ChmParsingException`.
    fn walk(data: &'a [u8], files: &Itsf, directory: &Itsp) -> Built<Self> {
        let mut listing = Self::default();
        let dir_offset = files
            .dir_offset
            .wrapping_add(i64::from(directory.header_len)) as i32;
        let mut processed = HashSet::new();
        let mut block = directory.index_head;
        let mut walked_bytes: usize = 0;
        while block >= 0 {
            let start = block
                .wrapping_mul(directory.block_len)
                .wrapping_add(dir_offset);
            let chunk = copy_of_range(data, start, start.wrapping_add(directory.block_len))?;
            walked_bytes = walked_bytes.saturating_add(chunk.len());
            if walked_bytes > MAX_LISTING_BYTES {
                return Err(Thrown::Undecidable(
                    Undecidable::Heap,
                    "ChmExtractor: PMGL directory bytes exceed what froe walks; whether the \
                     image's heap holds them is not part of the input",
                ));
            }
            let walked = pmgl(chunk).and_then(|(free_space, next)| {
                listing.segment(chunk, free_space)?;
                Ok(next)
            });
            let next = match walked {
                Ok(next) => next,
                Err(Thrown::ChmParsing(_)) => break,
                Err(thrown) => return Err(thrown),
            };
            processed.insert(block);
            if processed.contains(&next) {
                break;
            }
            block = next;
        }
        Ok(listing)
    }

    /// `enumerateOneSegment`: a PMGL chunk's entries, up to its free space.
    fn segment(&mut self, chunk: &'a [u8], free_space: i64) -> Built<()> {
        let length = chunk.len() as i64;
        let mut place: i32 = 0x14;
        while place > 0 && i64::from(place) < length - free_space {
            if self.entries.len() >= MAX_LISTING_ENTRIES {
                return Err(Thrown::Undecidable(
                    Undecidable::Heap,
                    "ChmExtractor: PMGL directory entries exceed what froe holds; whether the \
                     image's heap does is not part of the input",
                ));
            }
            // The name length's loop never runs (a `byte` is never
            // `>= 0x80`): one byte's low seven bits.
            let name_length = i32::from(chunk[place as usize]) & 0x7f;
            place += 1;
            if name_length as usize > chunk.len() {
                return Err(Thrown::ChmParsing("Bad data of a string length."));
            }
            let name = copy_of_range(chunk, place, place + name_length)?;
            let index = self.entries.len();
            if self.control_data.is_none() && contains(name, b"ControlData") {
                self.control_data = Some(index);
            }
            if self.reset_table.is_none() && contains(name, b"ResetTable") {
                self.reset_table = Some(index);
            }
            place += name_length + 1;
            let offset = encint(chunk, &mut place)?;
            let length = encint(chunk, &mut place)?;
            self.entries.push(Entry {
                name,
                offset,
                length,
            });
        }
        Ok(())
    }
}

/// `ChmPmglHeader.parse`: the chunk's free space and next block.
fn pmgl(chunk: &[u8]) -> Built<(i64, i32)> {
    if chunk.len() < 0x14 {
        return tika(format!(
            "{PMGL_HEADER} we only know how to deal with a 0x14 byte structures"
        ));
    }
    let free_space = i64::from(int32(chunk, 4));
    if free_space < 0 {
        return tika(format!("Bad PMGLheader.FreeSpace={free_space}"));
    }
    if &chunk[..4] != b"PMGL" {
        return Err(Thrown::ChmParsing(
            "org.apache.tika.parser.chm.accessor.ChmPmglHeader pmgl != pmgl.signature",
        ));
    }
    Ok((free_space, int32(chunk, 16)))
}

/// `getEncint`: a big-endian base-128 number, its high bit marking
/// continuation, kept to an `int` (`BigInteger.intValue`). A number
/// running off the chunk throws `ArrayIndexOutOfBoundsException`.
fn encint(chunk: &[u8], place: &mut i32) -> Built<i32> {
    let mut value = 0u32;
    if (*place as usize) < chunk.len() {
        loop {
            let byte = *chunk.get(*place as usize).ok_or(Thrown::Runtime)?;
            value = (value << 7).wrapping_add(u32::from(byte & 0x7f));
            *place += 1;
            if byte < 0x80 {
                break;
            }
        }
    }
    Ok(value.cast_signed())
}

/// Whether `name` (a Java `String` decoded from UTF-8, whose ASCII
/// characters are its ASCII bytes) contains `part`.
fn contains(name: &[u8], part: &[u8]) -> bool {
    name.windows(part.len()).any(|window| window == part)
}

/// `ChmLzxcControlData.parse` of `chunk` (`None` for the `null` the
/// constructor passes when the input holds no `LZXC` past its fifth byte).
fn control_data(chunk: Option<&[u8]>) -> Built<()> {
    let Some(chunk) = chunk.filter(|chunk| chunk.len() >= 0x18) else {
        return Err(Thrown::ChmParsing("we want at least 0x18 bytes"));
    };
    let version = signed_or(chunk, 8);
    let reset_interval = signed_or(chunk, 12);
    let mut window_size = i64::from(signed_or(chunk, 16));
    if version == 2 {
        window_size = window_size.wrapping_mul(0x8000);
    }
    if window_size == 0 || reset_interval == 0 {
        return Err(Thrown::ChmParsing(
            "window size / resetInterval should be more than zero",
        ));
    }
    if window_size == 1 {
        return Err(Thrown::ChmParsing(
            "window size / resetInterval should be more than 1",
        ));
    }
    if &chunk[4..8] != b"LZXC" {
        return Err(Thrown::ChmParsing(
            "the signature does not seem to be correct",
        ));
    }
    Ok(())
}

/// `ChmLzxcResetTable.parse` of `chunk`.
fn reset_table(chunk: &[u8]) -> Built<()> {
    // Four `int`s read without a length check.
    if chunk.len() < 16 {
        return Err(Thrown::Runtime);
    }
    let version = int32(chunk, 0);
    let block_count = int32(chunk, 4);
    // Three `long`s, each byte checked.
    if chunk.len() < 40 {
        return tika("data is too small to calculate address block");
    }
    // `enumerateBlockAddresses`: an array of at most 5000 addresses, as
    // many read as the rest of the chunk holds; one past the array is
    // rethrown as a `TikaException` with its message.
    let remaining = (chunk.len() - 40) / 8;
    let mut count = i64::from(block_count).min(5000);
    if count < 0 && remaining > 0 {
        count = remaining as i64;
    }
    if count < 0 {
        // `NegativeArraySizeException`.
        return Err(Thrown::Runtime);
    }
    if remaining as i64 > count {
        return tika(format!("Index {count} out of bounds for length {count}"));
    }
    if version != 2 {
        return Err(Thrown::ChmParsing(
            "does not seem currect version of chmLzxcResetTable",
        ));
    }
    Ok(())
}

/// `new ChmExtractor(stream)` over `data`, the whole input.
pub(super) fn construct(data: &[u8]) -> Built<()> {
    let header = itsf(data)?;
    let directory = itsp(data, &header)?;
    let listing = Listing::walk(data, &header, &directory)?;
    let entry = |index: Option<usize>| index.map(|index| &listing.entries[index]);
    // `ChmCommons.indexOfResetTableBlock`: four bytes before the first
    // `LZXC`.
    let lzxc = data
        .windows(4)
        .position(|window| window == b"LZXC")
        .map_or(-1, |at| at as i64);
    let reset_data = lzxc - 4;
    let control = if reset_data > 0 {
        // `List.get(-1)` throws `IndexOutOfBoundsException`.
        let control = entry(listing.control_data).ok_or(Thrown::Runtime)?;
        let from = reset_data as i32;
        Some(copy_of_range(
            data,
            from,
            from.wrapping_add(control.length),
        )?)
    } else {
        None
    };
    control_data(control)?;
    let reset = entry(listing.reset_table).ok_or(Thrown::Runtime)?;
    let start = header.data_offset.wrapping_add(i64::from(reset.offset)) as i32;
    if i64::from(start) >= data.len() as i64 {
        return Err(Thrown::ChmParsing(
            "cannot parse chm file index > data.length",
        ));
    }
    reset_table(copy_of_range(
        data,
        start,
        start.wrapping_add(reset.length),
    )?)?;
    // `ChmCommons.indexOf(list, "Content")` over each entry's `toString`,
    // in which only the name can hold it; `List.get(-1)` throws.
    if !listing
        .entries
        .iter()
        .any(|entry| contains(entry.name, b"Content"))
    {
        return Err(Thrown::Runtime);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::parse_chm;
    use super::{MAX_LISTING_BYTES, MAX_LISTING_ENTRIES};
    use crate::java_charset::JdkCharsets;
    use crate::tika::{ExtractionError, Metadata, Options, Undecidable};

    /// Multiplicative inverse of an odd `u32` modulo `2^32`.
    fn inv_mod_2_32(x: u32) -> u32 {
        let mut inv = 1_u32;
        for _ in 0..5 {
            inv = inv.wrapping_mul(2_u32.wrapping_sub(x.wrapping_mul(inv)));
        }
        inv
    }

    fn build_coprime_pmgl_chm(block_len: i32, free_space: i32, chunk_count: usize) -> Vec<u8> {
        const ITSF_OFFSET: usize = 0;
        const ITSF_LEN: usize = 0x60;
        const ITSP_OFFSET: usize = ITSF_LEN;
        const ITSP_LEN: usize = 0x54;
        const PMGL_BASE: usize = ITSP_OFFSET + ITSP_LEN;
        const PMGL_HEADER_LEN: usize = 0x14;

        let inv = inv_mod_2_32(block_len as u32);
        let dir_offset = PMGL_BASE as i32;

        // Pick `chunk_count` 20-byte-spaced offsets whose modular block IDs are non-negative.
        let mut slots = Vec::with_capacity(chunk_count);
        let mut slot = 0_usize;
        while slots.len() < chunk_count {
            let offset = (PMGL_BASE + slot * PMGL_HEADER_LEN) as i32;
            let block = offset.wrapping_sub(dir_offset).wrapping_mul(inv as i32);
            if block >= 0 {
                slots.push((offset as usize, block));
            }
            slot += 1;
        }

        let header_area_end = PMGL_BASE + slot * PMGL_HEADER_LEN;
        let total_len = header_area_end + block_len as usize;
        let mut data = vec![0_u8; total_len];

        // ITSF header (v3, header_len = 0x60, dir_offset = ITSP_OFFSET).
        data[ITSF_OFFSET..ITSF_OFFSET + 4].copy_from_slice(b"ITSF");
        data[ITSF_OFFSET + 4..ITSF_OFFSET + 8].copy_from_slice(&3_i32.to_le_bytes());
        data[ITSF_OFFSET + 8..ITSF_OFFSET + 12].copy_from_slice(&(ITSF_LEN as i32).to_le_bytes());
        data[ITSF_OFFSET + 72..ITSF_OFFSET + 80]
            .copy_from_slice(&(ITSP_OFFSET as i64).to_le_bytes());

        // ITSP header (v1, header_len = 0x54, block_len, index_head = first block).
        data[ITSP_OFFSET..ITSP_OFFSET + 4].copy_from_slice(b"ITSP");
        data[ITSP_OFFSET + 4..ITSP_OFFSET + 8].copy_from_slice(&1_i32.to_le_bytes());
        data[ITSP_OFFSET + 8..ITSP_OFFSET + 12].copy_from_slice(&(ITSP_LEN as i32).to_le_bytes());
        data[ITSP_OFFSET + 16..ITSP_OFFSET + 20].copy_from_slice(&block_len.to_le_bytes());
        data[ITSP_OFFSET + 32..ITSP_OFFSET + 36].copy_from_slice(&slots[0].1.to_le_bytes());

        // Populate every 20-byte slot with "PMGL" so any `encint` scanning across headers stops
        // at `'P'` (`0x50 < 0x80`); chain the selected non-negative `slots` via `next`.
        for idx in 0..slot {
            let at = PMGL_BASE + idx * PMGL_HEADER_LEN;
            data[at..at + 4].copy_from_slice(b"PMGL");
            data[at + 4..at + 8].copy_from_slice(&free_space.to_le_bytes());
            data[at + 16..at + 20].copy_from_slice(&(-1_i32).to_le_bytes());
        }
        for pair in slots.windows(2) {
            let at = pair[0].0;
            let next_block = pair[1].1;
            data[at + 16..at + 20].copy_from_slice(&next_block.to_le_bytes());
        }
        data
    }

    #[test]
    fn coprime_overlapping_pmgl_blocks_stop_at_entry_cap_without_oom() {
        // Odd block_len (coprime to 2^32) with 300 overlapping chunks in a ~26 KB buffer, each
        // producing thousands of entries from the shared zero tail (> MAX_LISTING_ENTRIES).
        const {
            assert!(300 * 2_000 > MAX_LISTING_ENTRIES);
        }
        let data = build_coprime_pmgl_chm(16_385, 500, 300);
        assert!(data.len() < 40_000);

        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err =
            parse_chm(&data, "application/vnd.ms-htmlhelp", &mut metadata, options).unwrap_err();
        assert!(
            matches!(
                err,
                ExtractionError::Undecidable {
                    cause: Undecidable::Heap,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn coprime_overlapping_pmgl_blocks_stop_at_walked_bytes_cap() {
        // Empty chunks (`free_space = block_len - 20`) still hit MAX_LISTING_BYTES (64 MiB)
        // in a ~110 KB buffer.
        let block_len = 65_537_i32;
        let needed_chunks = MAX_LISTING_BYTES / (block_len as usize) + 2;
        let data = build_coprime_pmgl_chm(block_len, block_len - 20, needed_chunks);
        assert!(data.len() < 200_000);

        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err =
            parse_chm(&data, "application/vnd.ms-htmlhelp", &mut metadata, options).unwrap_err();
        assert!(
            matches!(
                err,
                ExtractionError::Undecidable {
                    cause: Undecidable::Heap,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }
}
