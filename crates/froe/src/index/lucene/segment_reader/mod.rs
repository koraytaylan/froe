//! Reading one committed Lucene 4.7 segment back whole: its field infos,
//! live documents, terms with their postings, norms, doc values and stored
//! fields.
//!
//! [`super::term_lookup`] answers one `TermQuery`; this is what Lucene's
//! `IndexWriter` needs of an existing segment when it updates an index
//! incrementally (`docs/analysis/write-index-lifecycle.md` §6.6): the
//! `:path` terms its buffered deletes resolve against, and — for a merge —
//! every posting, value and stored record, which `SegmentMerger` reads
//! through the segment's own codec and writes again.
//!
//! The formats are the writer's own, read back (`lucene-4-7-codec.md`). A
//! segment is decoded into memory: the incremental writer holds at most the
//! segments one merge combines.

mod bytes;
mod postings;
mod stored;
mod values;

use std::collections::BTreeMap;

use crate::error::{Error, Result};
use crate::index::lucene::codec::field_infos::{DocValuesType, FieldInfo};
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::compound::strip_segment_name;
use crate::index::lucene::segments::SegmentEntry;

pub(crate) use bytes::{ByteInput, packed_length, unpack, zig_zag_decode};
#[cfg(test)]
pub(crate) use postings::SINGLE_BLOCK_WIDTHS;
pub use postings::{DecodedPosition, DecodedPosting, DecodedTerm};
pub use stored::{StoredChunk, StoredDocument};
pub(crate) use stored::{read_compressed_record, read_lucene40_record};
pub use values::DecodedDocValues;

/// Where a segment's files are read from.
pub trait IndexFiles {
    /// The whole file `name`.
    ///
    /// # Errors
    ///
    /// A file that is absent or unreadable.
    fn read_file(&self, name: &str) -> Result<Vec<u8>>;

    /// The length of file `name`, as `Directory.fileLength` answers.
    ///
    /// # Errors
    ///
    /// A file that is absent or unreadable.
    fn file_length(&self, name: &str) -> Result<u64> {
        Ok(self.read_file(name)?.len() as u64)
    }
}

/// `Lucene46FieldInfosFormat` flag bits.
const IS_INDEXED: u8 = 0x1;
const STORE_TERM_VECTOR: u8 = 0x2;
const STORE_OFFSETS_IN_POSTINGS: u8 = 0x4;
const OMIT_NORMS: u8 = 0x10;
const STORE_PAYLOADS: u8 = 0x20;
const OMIT_TERM_FREQ_AND_POSITIONS: u8 = 0x40;
const OMIT_POSITIONS: u8 = 0x80;

/// One field as a segment's `.fnm` records it, with the two flags the
/// writer's own field info does not carry.
#[derive(Clone, Debug)]
pub struct ReadFieldInfo {
    /// The field as the writer models it.
    pub info: FieldInfo,
    /// `STORE_PAYLOADS`.
    pub payloads: bool,
    /// `STORE_TERM_VECTOR`.
    pub term_vectors: bool,
}

/// One segment's files, each by its segment-stripped name (`.fnm`,
/// `_Lucene41_0.doc`), and what its commit entry says of it.
pub struct SegmentFiles {
    /// The segment's name.
    pub name: String,
    /// The codec `segments_N` names.
    pub codec_name: String,
    /// `maxDoc`.
    pub document_count: i32,
    files: BTreeMap<String, Vec<u8>>,
    live: Option<Vec<bool>>,
}

impl SegmentFiles {
    /// Reads the segment `entry` names: inside its compound file or loose,
    /// and its deletions file when it has one.
    ///
    /// # Errors
    ///
    /// A file that is missing or malformed.
    pub fn open(files: &dyn IndexFiles, entry: &SegmentEntry) -> Result<Self> {
        let mut contents = BTreeMap::new();
        if entry.info.compound {
            let table_name = format!("{}.cfe", entry.name);
            let table = files.read_file(&table_name)?;
            let data = files.read_file(&format!("{}.cfs", entry.name))?;
            let mut input = ByteInput::new(&table_name, &table);
            input.header("CompoundFileWriterEntries", 0, 0)?;
            let count = input.length_vint()?;
            for _ in 0..count {
                let name = input.string()?;
                let offset = usize::try_from(input.long()?)
                    .map_err(|_| input.malformed("a negative compound offset"))?;
                let length = usize::try_from(input.long()?)
                    .map_err(|_| input.malformed("a negative compound length"))?;
                let bytes = data
                    .get(offset..offset.saturating_add(length))
                    .ok_or_else(|| input.malformed(format!("{name} past the compound file")))?;
                contents.insert(name, bytes.to_vec());
            }
        } else {
            for name in &entry.info.files {
                if name
                    .rsplit_once('.')
                    .is_some_and(|(_, extension)| extension == "si")
                {
                    continue;
                }
                contents.insert(strip_segment_name(name).to_owned(), files.read_file(name)?);
            }
        }
        let live = match entry.deletions_file_name() {
            Some(name) => Some(read_live_documents(
                &name,
                &files.read_file(&name)?,
                entry.info.document_count,
            )?),
            None => None,
        };
        Ok(Self {
            name: entry.name.clone(),
            codec_name: entry.codec_name.clone(),
            document_count: entry.info.document_count,
            files: contents,
            live,
        })
    }

    /// The file whose stripped name ends with `.<extension>`.
    pub(crate) fn file(&self, extension: &str) -> Option<(&str, &[u8])> {
        let suffix = format!(".{extension}");
        self.files
            .iter()
            .find(|(name, _)| name.ends_with(&suffix))
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
    }

    /// The file, or a failure naming it.
    pub(crate) fn required(&self, extension: &str) -> Result<(&str, &[u8])> {
        self.file(extension).ok_or_else(|| Error::InvalidFormat {
            details: format!("segment {} has no .{extension} file", self.name),
        })
    }

    /// Whether document `document` is live.
    #[must_use]
    pub fn is_live(&self, document: i32) -> bool {
        match &self.live {
            None => true,
            Some(bits) => usize::try_from(document)
                .ok()
                .and_then(|at| bits.get(at))
                .copied()
                .unwrap_or(false),
        }
    }

    /// The live bits, when the segment has deletions.
    #[must_use]
    pub fn live_documents(&self) -> Option<&[bool]> {
        self.live.as_deref()
    }

    /// `.fnm`, in file order — which is field-number order.
    ///
    /// # Errors
    ///
    /// A malformed `.fnm`.
    pub fn field_infos(&self) -> Result<Vec<ReadFieldInfo>> {
        let (name, bytes) = self.required("fnm")?;
        read_field_infos(name, bytes)
    }
}

/// `Lucene46FieldInfosReader`.
pub(crate) fn read_field_infos(name: &str, bytes: &[u8]) -> Result<Vec<ReadFieldInfo>> {
    let mut input = ByteInput::new(name, bytes);
    input.header("Lucene46FieldInfos", 0, 0)?;
    let count = input.length_vint()?;
    let mut fields = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let field_name = input.string()?;
        let number = input.vint()?;
        let bits = input.byte()?;
        let indexed = bits & IS_INDEXED != 0;
        let options = if !indexed {
            IndexOptions::DocumentsAndFrequenciesAndPositions
        } else if bits & OMIT_TERM_FREQ_AND_POSITIONS != 0 {
            IndexOptions::Documents
        } else if bits & OMIT_POSITIONS != 0 {
            IndexOptions::DocumentsAndFrequencies
        } else if bits & STORE_OFFSETS_IN_POSTINGS != 0 {
            IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets
        } else {
            IndexOptions::DocumentsAndFrequenciesAndPositions
        };
        let types = input.byte()?;
        let doc_values = doc_values_type(&input, types & 0x0f)?;
        let norms = doc_values_type(&input, types >> 4)?;
        let doc_values_generation = input.long()?;
        let attributes = input.string_map()?;
        fields.push(ReadFieldInfo {
            info: FieldInfo {
                name: field_name,
                number,
                indexed,
                options,
                omits_norms: bits & OMIT_NORMS != 0,
                store_payloads: bits & STORE_PAYLOADS != 0,
                doc_values,
                norms,
                doc_values_generation,
                attributes,
            },
            payloads: bits & STORE_PAYLOADS != 0,
            term_vectors: bits & STORE_TERM_VECTOR != 0,
        });
    }
    Ok(fields)
}

fn doc_values_type(input: &ByteInput<'_>, code: u8) -> Result<Option<DocValuesType>> {
    Ok(match code {
        0 => None,
        1 => Some(DocValuesType::Numeric),
        2 => Some(DocValuesType::Binary),
        3 => Some(DocValuesType::Sorted),
        4 => Some(DocValuesType::SortedSet),
        other => return Err(input.malformed(format!("doc-values type code {other}"))),
    })
}

/// Maximum size of an in-memory live-documents bit vector (16 MiB = 128M documents).
pub(crate) const MAX_LIVE_BITS_BYTES: usize = 16 << 20;

/// `Lucene40LiveDocsFormat`'s `BitVector`: dense, or cleared d-gaps.
fn read_live_documents(name: &str, bytes: &[u8], document_count: i32) -> Result<Vec<bool>> {
    let raw = read_live_bits(name, bytes, document_count)?;
    let count = usize::try_from(document_count).map_err(|_| Error::InvalidFormat {
        details: format!("{name}: negative document count {document_count}"),
    })?;
    if count > raw.len().saturating_mul(8) {
        return Err(Error::InvalidFormat {
            details: format!(
                "{name} has {} live-bit bytes, too few for {count} documents",
                raw.len()
            ),
        });
    }
    Ok((0..count)
        .map(|document| {
            raw.get(document / 8)
                .is_some_and(|byte| byte & (1 << (document % 8)) != 0)
        })
        .collect())
}

fn validate_live_bits_size(
    input: &ByteInput<'_>,
    raw_size: i32,
    max_docs: usize,
    document_count: i32,
) -> Result<(usize, usize)> {
    let size = usize::try_from(raw_size).map_err(|_| input.malformed("a negative size"))?;
    if size > max_docs {
        return Err(input.malformed(format!("{size} bits for {document_count} documents")));
    }
    let byte_len = size.div_ceil(8);
    if byte_len > MAX_LIVE_BITS_BYTES {
        return Err(input.malformed(format!(
            "{size} bits ({byte_len} bytes) exceeds limit of {MAX_LIVE_BITS_BYTES} bytes"
        )));
    }
    Ok((size, byte_len))
}

/// The `BitVector`'s bytes, document `n` at bit `n % 8` of byte `n / 8`.
///
/// A bit vector's size is refused above `document_count` or
/// [`MAX_LIVE_BITS_BYTES`] before its bits are allocated: Lucene asserts
/// `size == document_count`.
///
/// Lucene 4.7.2's `BitVector(Directory, String, IOContext)` reads every
/// version `CodecUtil.checkHeader` admits (`VERSION_START` 0 to
/// `VERSION_CURRENT` 1) and the header-less `VERSION_PRE`: before
/// `VERSION_DGAPS_CLEARED` (1) a sparse vector lists its *set* bytes
/// (`readSetDgaps`) and the bits mark deleted documents, so they are
/// inverted (`invertAll`, the unused bits of the last byte kept clear).
/// Oak never writes such a file: every Lucene 4 codec writes
/// `VERSION_CURRENT`, and oak-lucene 1.90.0's `Codec` services register
/// no `Lucene3x`, whose segments alone could carry an older `.del`. They
/// are read as Lucene reads them all the same.
pub(crate) fn read_live_bits(name: &str, bytes: &[u8], document_count: i32) -> Result<Vec<u8>> {
    /// `BitVector.VERSION_PRE`: no header.
    const VERSION_PRE: i32 = -1;
    /// `BitVector.VERSION_DGAPS_CLEARED`, also `VERSION_CURRENT`.
    const VERSION_DGAPS_CLEARED: i32 = 1;
    let mut input = ByteInput::new(name, bytes);
    let max_docs = usize::try_from(document_count)
        .map_err(|_| input.malformed(format!("a negative document count {document_count}")))?;
    let first = input.int()?;
    let (version, size) = if first == -2 {
        let version = input.header("BitVector", 0, VERSION_DGAPS_CLEARED)?;
        (version, input.int()?)
    } else {
        (VERSION_PRE, first)
    };
    let (mut raw, size) = if size == -1 {
        let raw_size = input.int()?;
        let (size, byte_len) = validate_live_bits_size(&input, raw_size, max_docs, document_count)?;
        let count =
            usize::try_from(input.int()?).map_err(|_| input.malformed("a negative count"))?;
        if count > size {
            return Err(input.malformed(format!("count {count} exceeds bit-vector size {size}")));
        }
        let cleared_dgaps = version >= VERSION_DGAPS_CLEARED;
        // `readClearedDgaps` starts from every bit set and counts the
        // cleared ones down; `readSetDgaps` from none, counting the set.
        let mut bits = vec![if cleared_dgaps { 0xffu8 } else { 0 }; byte_len];
        let mut left = if cleared_dgaps {
            size.saturating_sub(count)
        } else {
            count
        };
        let mut last = 0usize;
        while left > 0 {
            last += input.length_vint()?;
            let byte = input.byte()?;
            *bits
                .get_mut(last)
                .ok_or_else(|| input.malformed("a d-gap past the end"))? = byte;
            let counted = if cleared_dgaps {
                8 - byte.count_ones() as usize
            } else {
                byte.count_ones() as usize
            };
            left = left.saturating_sub(counted);
        }
        (bits, size)
    } else {
        let (size, byte_len) = validate_live_bits_size(&input, size, max_docs, document_count)?;
        let _count = input.int()?;
        (input.take(byte_len)?.to_vec(), size)
    };
    if version < VERSION_DGAPS_CLEARED {
        // `invertAll`, then `clearUnusedBits`.
        for byte in &mut raw {
            *byte = !*byte;
        }
        if let Some(last) = raw.last_mut()
            && size % 8 != 0
        {
            *last &= (1u8 << (size % 8)) - 1;
        }
    }
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::{read_live_bits, read_live_documents};
    use crate::index::lucene::CODEC_MAGIC;

    /// A `.del` file: `-2`, `CodecUtil.writeHeader("BitVector", version)`
    /// and `body`; or, for `None`, the header-less `VERSION_PRE` `body`.
    fn file(version: Option<i32>, body: &[i32], tail: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        if let Some(version) = version {
            bytes.extend((-2i32).to_be_bytes());
            bytes.extend(CODEC_MAGIC.to_be_bytes());
            bytes.push(9);
            bytes.extend(b"BitVector");
            bytes.extend(version.to_be_bytes());
        }
        for value in body {
            bytes.extend(value.to_be_bytes());
        }
        bytes.extend(tail);
        bytes
    }

    // Lucene 4.7.2's `BitVector` reads `checkHeader`'s whole range
    // (`VERSION_START` 0 to `VERSION_CURRENT` 1) and the header-less
    // `VERSION_PRE`. Before `VERSION_DGAPS_CLEARED` the bits mark deleted
    // documents and a sparse vector lists its set bytes, so the bits are
    // inverted, the unused bits of the last byte cleared (task 1375
    // review, L1). Ten documents, the third and the ninth deleted.
    #[test]
    fn every_version_bit_vector_reads_is_read_as_lucene_reads_it() {
        let live = vec![0b1111_1011u8, 0b0000_0010];
        let deleted = [0b0000_0100u8, 0b0000_0001];
        // `VERSION_DGAPS_CLEARED`: dense, then cleared d-gaps.
        let dense = file(Some(1), &[10, 8], &live);
        assert_eq!(read_live_bits("_0_1.del", &dense, 10).expect("reads"), live);
        let sparse = file(Some(1), &[-1, 10, 8], &[0, 0b1111_1011, 1, 0b1111_1110]);
        assert_eq!(
            read_live_bits("_0_1.del", &sparse, 10).expect("reads"),
            [0b1111_1011, 0b1111_1110]
        );
        // `VERSION_START` and `VERSION_PRE`: deleted bits, inverted.
        for version in [Some(0), None] {
            let dense = file(version, &[10, 2], &deleted);
            assert_eq!(
                read_live_bits("_0_1.del", &dense, 10).expect("reads"),
                live,
                "{version:?}"
            );
            let sparse = file(version, &[-1, 10, 2], &[0, deleted[0], 1, deleted[1]]);
            assert_eq!(
                read_live_bits("_0_1.del", &sparse, 10).expect("reads"),
                live,
                "{version:?}"
            );
        }
        // Past `VERSION_CURRENT`: `checkHeader` refuses it.
        assert!(read_live_bits("_0_1.del", &file(Some(2), &[10, 8], &live), 10).is_err());
    }

    #[test]
    fn dense_del_smaller_than_document_count_is_rejected_without_oom() {
        // 16-byte dense `.del` (`VERSION_PRE`, `size = 0`, `count = 0`, 8 trailing bytes)
        // with `document_count = i32::MAX` must be rejected rather than allocating ~2.15 GB.
        let dense_16 = file(None, &[0, 0], &[0; 8]);
        assert_eq!(dense_16.len(), 16);
        assert!(read_live_documents("_0_1.del", &dense_16, i32::MAX).is_err());
        // Dense `.del` claiming more bits than `document_count` is also rejected.
        assert!(read_live_bits("_0_1.del", &file(Some(1), &[11, 8], &[0xff, 0x07]), 10).is_err());
    }

    #[test]
    fn sparse_del_with_huge_size_or_excess_count_is_rejected_without_alloc() {
        // 20-byte sparse `.del` (`VERSION_PRE`, `-1`, `size = i32::MAX`, `count = i32::MAX`,
        // 8 trailing bytes) must be rejected before allocating 256 MiB.
        let sparse_20 = file(None, &[-1, i32::MAX, i32::MAX], &[0; 8]);
        assert_eq!(sparse_20.len(), 20);
        assert!(read_live_bits("_0_1.del", &sparse_20, i32::MAX).is_err());
        // Sparse `count > size` is also rejected.
        assert!(read_live_bits("_0_1.del", &file(Some(1), &[-1, 10, 11], &[]), 10).is_err());
    }
}
