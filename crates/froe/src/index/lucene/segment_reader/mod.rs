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

/// `Lucene40LiveDocsFormat`'s `BitVector`: dense, or cleared d-gaps.
fn read_live_documents(name: &str, bytes: &[u8], document_count: i32) -> Result<Vec<bool>> {
    let raw = read_live_bits(name, bytes, document_count)?;
    let count = usize::try_from(document_count).unwrap_or(0);
    Ok((0..count)
        .map(|document| {
            raw.get(document / 8)
                .is_some_and(|byte| byte & (1 << (document % 8)) != 0)
        })
        .collect())
}

/// The `BitVector`'s bytes, document `n` at bit `n % 8` of byte `n / 8`.
///
/// A sparse vector's size is refused above `document_count` before its
/// bits are allocated: Lucene asserts the two are equal.
pub(crate) fn read_live_bits(name: &str, bytes: &[u8], document_count: i32) -> Result<Vec<u8>> {
    let mut input = ByteInput::new(name, bytes);
    let first = input.int()?;
    let size = if first == -2 {
        input.header("BitVector", 0, 1)?;
        input.int()?
    } else {
        first
    };
    let raw = if size == -1 {
        let size = usize::try_from(input.int()?).map_err(|_| input.malformed("a negative size"))?;
        if size > usize::try_from(document_count).unwrap_or(0) {
            return Err(input.malformed(format!("{size} bits for {document_count} documents")));
        }
        let count =
            usize::try_from(input.int()?).map_err(|_| input.malformed("a negative count"))?;
        let mut bits = vec![0xffu8; size.div_ceil(8)];
        let mut cleared = size.saturating_sub(count);
        let mut last = 0usize;
        while cleared > 0 {
            last += input.length_vint()?;
            let byte = input.byte()?;
            *bits
                .get_mut(last)
                .ok_or_else(|| input.malformed("a d-gap past the end"))? = byte;
            cleared = cleared.saturating_sub(8 - byte.count_ones() as usize);
        }
        bits
    } else {
        let size = usize::try_from(size).map_err(|_| input.malformed("a negative size"))?;
        let _count = input.int()?;
        input.take(size.div_ceil(8))?.to_vec()
    };
    Ok(raw)
}
