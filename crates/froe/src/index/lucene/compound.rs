//! The compound file's table of contents.
//!
//! `docs/analysis/index-lucene-storage.md` §8.6 specifies it, from
//! `org/apache/lucene/store/CompoundFileDirectory.java`. The `.cfs` holds
//! the bytes; the `.cfe` beside it says where each sub-file starts.

use std::collections::HashSet;
use std::io::{Read, Seek};

use crate::index::lucene::codec_header::read_codec_header;
use crate::index::lucene::read::{LuceneReadError, LuceneResult, Reader};

/// `CompoundFileWriter.DATA_CODEC`.
pub const COMPOUND_DATA_CODEC_NAME: &str = "CompoundFileWriterData";

/// `CompoundFileWriter.ENTRY_CODEC`.
pub const COMPOUND_ENTRY_CODEC_NAME: &str = "CompoundFileWriterEntries";

/// The only version 4.7.2 writes or reads, for both.
pub const COMPOUND_VERSION: i32 = 0;

/// A generous bound for an entry name.
const NAME_BOUND: usize = 4 * 1024;

/// One sub-file inside a `.cfs`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CompoundEntry {
    /// The **segment-stripped** name: `.fdt`, never `_0.fdt`.
    pub name: String,
    /// Where its bytes start in the `.cfs`.
    pub offset: i64,
    /// How many bytes they occupy.
    pub length: i64,
}

/// A parsed `.cfe`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CompoundTableOfContents {
    /// The entries, in file order — which is **not** offset order.
    pub entries: Vec<CompoundEntry>,
}

impl CompoundTableOfContents {
    /// Looks one up by a name that may or may not carry the segment prefix.
    ///
    /// `CompoundFileDirectory` looks up by
    /// `IndexFileNames.stripSegmentName(name)`, so a caller holding
    /// `_0.fdt` and a caller holding `.fdt` must reach the same entry.
    #[must_use]
    pub fn entry(&self, name: &str) -> Option<&CompoundEntry> {
        let stripped = strip_segment_name(name);
        self.entries.iter().find(|entry| entry.name == stripped)
    }
}

/// `IndexFileNames.stripSegmentName`: everything up to and including the
/// segment prefix is cut.
///
/// The prefix is `_` followed by the segment's base-36 name, ending at the
/// first `.` or `_` that begins the rest.
#[must_use]
pub fn strip_segment_name(name: &str) -> &str {
    if !name.starts_with('_') {
        return name;
    }
    // Lucene's own implementation scans for the first `.` or `_` after the
    // leading `_`; whichever comes first begins the stripped remainder.
    let rest = &name[1..];
    match rest.find(['.', '_']) {
        Some(position) => &rest[position..],
        None => name,
    }
}

/// Reads a `.cfe`, given the length of the `.cfs` it describes.
///
/// Every entry is validated against that length before it is returned, so a
/// caller can read any entry without re-checking it.
pub fn read_table_of_contents<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    data_length: i64,
) -> LuceneResult<CompoundTableOfContents> {
    read_codec_header(
        reader,
        COMPOUND_ENTRY_CODEC_NAME,
        COMPOUND_VERSION,
        COMPOUND_VERSION,
    )?;
    let count_offset = reader.position()?;
    let count = reader.read_variable_int()?;
    if count < 0 {
        return Err(LuceneReadError::Malformed {
            file: reader.file_name().to_owned(),
            offset: count_offset,
            details: format!("entry count {count} is negative"),
        });
    }
    // Each entry costs at least 17 bytes — a one-byte length prefix and two
    // eight-byte numbers — so a count above what remains cannot be honest,
    // and this is checked before anything is reserved.
    let remaining = reader.remaining()?;
    let count = u64::from(count.unsigned_abs());
    if count.saturating_mul(17) > remaining {
        return Err(LuceneReadError::ImplausibleLength {
            file: reader.file_name().to_owned(),
            offset: count_offset,
            length: count,
            bound: remaining / 17,
        });
    }

    let file_name = reader.file_name().to_owned();
    let segment = file_name.split('.').next().unwrap_or_default();
    let mut entries: Vec<CompoundEntry> = Vec::with_capacity(count as usize);
    let mut seen: HashSet<String> = HashSet::with_capacity(count as usize);
    for _ in 0..count {
        let name_offset = reader.position()?;
        let name = reader.read_string(NAME_BOUND)?;

        // A name carrying its segment prefix cannot have come from Lucene's
        // own writer, which strips it. Accepting one would let a crafted
        // directory address the same bytes under two names. A stripped
        // name may still begin with `_`: a per-field format's segment
        // suffix, as `Lucene46Codec`'s `_Lucene41_0.doc`.
        if !segment.is_empty()
            && name
                .strip_prefix(segment)
                .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('_'))
        {
            return Err(LuceneReadError::Malformed {
                file: file_name,
                offset: name_offset,
                details: format!(
                    "entry name {name:?} carries a segment prefix; Lucene's own writer \
                     strips it, and two names for one file is not a namespace froe reads"
                ),
            });
        }
        if !seen.insert(name.clone()) {
            return Err(LuceneReadError::Malformed {
                file: file_name,
                offset: name_offset,
                details: format!("duplicate entry {name:?}"),
            });
        }

        let bounds_offset = reader.position()?;
        let offset = reader.read_long()?;
        let length = reader.read_long()?;
        if offset < 0 || length < 0 || offset.saturating_add(length) > data_length {
            return Err(LuceneReadError::Malformed {
                file: file_name,
                offset: bounds_offset,
                details: format!(
                    "entry {name:?} spans {offset}..{} of a compound file {data_length} \
                     bytes long",
                    offset.saturating_add(length)
                ),
            });
        }
        entries.push(CompoundEntry {
            name,
            offset,
            length,
        });
    }

    Ok(CompoundTableOfContents { entries })
}

/// Reads the `.cfs`'s own header, which every compound file opens with.
pub fn read_compound_data_header<Source: Read + Seek>(
    reader: &mut Reader<Source>,
) -> LuceneResult<()> {
    read_codec_header(
        reader,
        COMPOUND_DATA_CODEC_NAME,
        COMPOUND_VERSION,
        COMPOUND_VERSION,
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{
        COMPOUND_ENTRY_CODEC_NAME, COMPOUND_VERSION, read_table_of_contents, strip_segment_name,
    };
    use crate::index::lucene::codec::data_output::CodecOutput;
    use crate::index::lucene::read::{LuceneReadError, Reader};

    fn encode_toc(entries: &[(&str, i64, i64)]) -> Vec<u8> {
        let mut out = CodecOutput::new(Vec::new());
        out.write_header(COMPOUND_ENTRY_CODEC_NAME, COMPOUND_VERSION)
            .expect("header");
        out.write_vint(entries.len() as i32).expect("count");
        for &(name, offset, length) in entries {
            out.write_string(name).expect("name");
            out.write_long(offset).expect("offset");
            out.write_long(length).expect("length");
        }
        out.into_inner()
    }

    #[test]
    fn rejects_segment_prefix_dot_and_underscore() {
        for prefixed in ["_0.fdt", "_0_Lucene41_0.doc"] {
            let bytes = encode_toc(&[(prefixed, 0, 10)]);
            let mut reader = Reader::new(Cursor::new(&bytes), "_0.cfe", bytes.len() as u64);
            let err = read_table_of_contents(&mut reader, 100)
                .expect_err("entry carrying its segment prefix must be rejected");
            assert!(
                matches!(err, LuceneReadError::Malformed { .. }),
                "unexpected error: {err:?}"
            );
            assert!(
                err.to_string().contains("carries a segment prefix"),
                "unexpected error: {err}"
            );
        }

        // A stripped per-field entry starting with `_` (not `_0_`) is valid.
        let bytes = encode_toc(&[("_Lucene41_0.doc", 0, 10), (".fdt", 10, 10)]);
        let mut reader = Reader::new(Cursor::new(&bytes), "_0.cfe", bytes.len() as u64);
        let toc = read_table_of_contents(&mut reader, 100).expect("valid stripped entries");
        assert_eq!(toc.entries.len(), 2);
        assert_eq!(strip_segment_name("_0_Lucene41_0.doc"), "_Lucene41_0.doc");
        assert!(toc.entry("_0_Lucene41_0.doc").is_some());
    }

    #[test]
    fn rejects_duplicate_entry() {
        let bytes = encode_toc(&[(".fdt", 0, 10), (".fdx", 10, 10), (".fdt", 20, 10)]);
        let mut reader = Reader::new(Cursor::new(&bytes), "_0.cfe", bytes.len() as u64);
        let err = read_table_of_contents(&mut reader, 100)
            .expect_err("duplicate entry must be rejected");
        assert!(
            matches!(err, LuceneReadError::Malformed { .. }),
            "unexpected error: {err:?}"
        );
        assert!(
            err.to_string().contains("duplicate entry"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn reads_large_table_of_contents_quickly() {
        let count = 20_000usize;
        let names: Vec<String> = (0..count).map(|index| format!(".f{index}")).collect();
        let mut out = CodecOutput::new(Vec::new());
        out.write_header(COMPOUND_ENTRY_CODEC_NAME, COMPOUND_VERSION)
            .expect("header");
        out.write_vint(count as i32).expect("count");
        for (index, name) in names.iter().enumerate() {
            out.write_string(name).expect("name");
            out.write_long((index as i64) * 8).expect("offset");
            out.write_long(8).expect("length");
        }
        let bytes = out.into_inner();
        let mut reader = Reader::new(Cursor::new(&bytes), "_0.cfe", bytes.len() as u64);
        let toc = read_table_of_contents(&mut reader, (count as i64) * 8)
            .expect("large unique TOC must parse");
        assert_eq!(toc.entries.len(), count);
        assert_eq!(toc.entry("_0.f19999").map(|e| e.offset), Some(19_999 * 8));
    }
}
