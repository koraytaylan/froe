//! A read-only `TermQuery` over a persisted Lucene 4.7 index: the stored
//! `:path` of the first live documents holding one term.
//!
//! This is the second store `UniquenessConstraintValidator` consults for a
//! hybrid definition's unique property (`write-index-lifecycle.md` §6.5.3,
//! the user's decision on question 3): `LuceneIndexPropertyQuery` runs
//! `TermQuery(propertyRelativePath, key)` against the index the tracker
//! opened — the last commit under `:data` — and takes the top ten hits'
//! stored paths. A property field omits norms and frequencies, so every hit
//! scores the same and the top ten are the first ten live documents in
//! index order: segment order, then document number.
//!
//! The commit, its segments, their files, `.fnm`, live documents and stored
//! fields are the search reader's (`search::reader::segment`): the latest
//! commit's leaves in `segments_N` order, each document's stored fields in
//! its codec's format. What stays here is the one-term walk: the
//! block-tree terms dictionary walked from its root block without the
//! `.tip` transducer (`lucene-4-7-codec.md` §7) and the term's `Lucene41`
//! document numbers (§6), with postings under the per-field `_Lucene41_0`
//! suffix in a `Lucene46` segment. Every length is checked against the
//! file before anything is allocated.

use std::io::{Read, Seek};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::codec::for_util::{BLOCK_SIZE, ForUtilFormats};
use crate::index::lucene::codec_header::read_codec_header;
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::read::{LuceneReadError, LuceneResult, Reader};
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::search::reader::segment::field_infos::{
    FieldInfos, has_frequencies, has_offsets, has_positions,
};
use crate::index::lucene::search::reader::segment::{
    CompositeSegments, SegmentReader, from_lucene, index_error,
};
use crate::index::lucene::segment_reader::ReadFieldInfo;
use crate::index::lucene::writer::StoredValue;
use crate::index::{IndexError, IndexResult};

pub(crate) mod compressed;

/// `FieldNames.PATH`: the stored field every Oak document carries.
const PATH_FIELD: &str = ":path";

/// The longest term or field name read.
const NAME_BOUND: usize = 64 * 1024;

/// The stored `:path` of up to `limit` live documents whose field `field`
/// holds `term`, in index order; empty when the definition has no `:data`
/// or no commit.
///
/// # Errors
///
/// A store read that fails, or an index file that is not what its name
/// says.
pub fn stored_paths_for_term(
    provider: &dyn SegmentProvider,
    definition_node: &NodeState<'_>,
    definition: &IndexDefinition,
    field: &str,
    term: &str,
    limit: usize,
) -> IndexResult<Vec<String>> {
    let Some(directory) = OakDirectory::open(
        provider,
        definition_node,
        definition,
        super::INDEX_DATA_CHILD_NAME,
    )?
    else {
        return Ok(Vec::new());
    };
    let Some(composite) = CompositeSegments::open(&directory).map_err(search_failure)? else {
        return Ok(Vec::new());
    };
    let mut paths = Vec::new();
    for leaf in composite.leaves() {
        if paths.len() >= limit {
            break;
        }
        let found = paths_for_term(leaf, field, term.as_bytes(), limit - paths.len())
            .map_err(search_failure)?;
        paths.extend(found);
    }
    Ok(paths)
}

/// A search-reader failure as the index error it carries — a store
/// failure or refusal opening a file — or as a malformed record.
fn search_failure(error: SearchError) -> IndexError {
    if index_error(&error).is_none() {
        return malformed(error.to_string());
    }
    match error {
        SearchError::Io(io) => {
            let description = io.to_string();
            match io.into_inner() {
                Some(inner) => match inner.downcast::<IndexError>() {
                    Ok(index) => *index,
                    Err(_) => malformed(description),
                },
                None => malformed(description),
            }
        }
        other => malformed(other.to_string()),
    }
}

fn malformed(details: String) -> IndexError {
    IndexError::Record(crate::Error::InvalidFormat { details })
}

/// The stored `:path` of up to `limit` live documents of `leaf` holding
/// `term` in `field`, in document order.
fn paths_for_term(
    leaf: &SegmentReader<'_>,
    field: &str,
    term: &[u8],
    limit: usize,
) -> Result<Vec<String>, SearchError> {
    let fields = leaf.field_infos();
    let Some(field_info) = fields.by_name(field) else {
        return Ok(Vec::new());
    };
    let found = find_term(
        &mut leaf.files().required(".tim")?,
        fields,
        field_info,
        term,
    )
    .map_err(from_lucene)?;
    let Some(found) = found else {
        return Ok(Vec::new());
    };
    let documents = read_documents(
        &mut leaf.files().required(".doc")?,
        &found,
        has_frequencies(field_info),
    )
    .map_err(from_lucene)?;
    let Some(path_number) = fields.by_name(PATH_FIELD).map(|info| info.info.number) else {
        return Ok(Vec::new());
    };
    let mut paths = Vec::new();
    for document in documents {
        if paths.len() >= limit {
            break;
        }
        if !leaf.is_live(document) {
            continue;
        }
        let stored = leaf.document(document)?;
        let path = stored
            .fields
            .into_iter()
            .find_map(|(number, value)| match value {
                StoredValue::Text(text) if number == path_number => Some(text),
                _ => None,
            });
        if let Some(path) = path {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// What a term's entry in the dictionary says about its postings.
struct FoundTerm {
    document_frequency: i32,
    document_start: u64,
    singleton: Option<i32>,
}

/// A `VInt` count or length, refused when negative or beyond what the
/// file still holds.
fn read_variable_length<Source: Read + Seek>(reader: &mut Reader<Source>) -> LuceneResult<usize> {
    let offset = reader.position()?;
    let length = reader.read_variable_int()?;
    let remaining = reader.remaining()?;
    match u64::try_from(length) {
        Ok(length) if length <= remaining => Ok(usize::try_from(length).unwrap_or(usize::MAX)),
        _ => Err(LuceneReadError::ImplausibleLength {
            file: reader.file_name().to_owned(),
            offset,
            length: u64::from(length.unsigned_abs()),
            bound: remaining,
        }),
    }
}

/// Reads a `VLong` the way `DataInput.readVLong` does.
fn read_variable_long<Source: Read + Seek>(reader: &mut Reader<Source>) -> LuceneResult<i64> {
    let offset = reader.position()?;
    let mut value = 0i64;
    for shift in (0..63).step_by(7) {
        let byte = reader.read_byte()?;
        value |= i64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(LuceneReadError::MalformedVariableInteger {
        file: reader.file_name().to_owned(),
        offset,
    })
}

/// A byte slice read as a `DataInput`.
struct Bytes<'bytes> {
    bytes: &'bytes [u8],
    at: usize,
}

impl<'bytes> Bytes<'bytes> {
    fn byte(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    fn variable_long(&mut self) -> Option<i64> {
        let mut value = 0i64;
        for shift in (0..63).step_by(7) {
            let byte = self.byte()?;
            value |= i64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn variable_int(&mut self) -> Option<i32> {
        i32::try_from(self.variable_long()?).ok()
    }

    fn take(&mut self, count: usize) -> Option<&'bytes [u8]> {
        let end = self.at.checked_add(count)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }
}

/// The field directory of `.tim`, then the walk from the field's root block.
///
/// Each directory entry carries `sumTotalTermFreq` only when **its own**
/// field records frequencies (`BlockTreeTermsReader`'s constructor reads
/// `fieldInfo.getIndexOptions() == DOCS_ONLY ? -1 : in.readVLong()` for the
/// entry's field), so an entry is decoded against `fields`, never against
/// the field being looked up: a `:fulltext` or analyzed field listed before
/// a `DOCS_ONLY` property field shifts every later entry otherwise.
fn find_term<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    fields: &FieldInfos,
    field: &ReadFieldInfo,
    term: &[u8],
) -> LuceneResult<Option<FoundTerm>> {
    read_codec_header(reader, "BLOCK_TREE_TERMS_DICT", 2, 2)?;
    read_codec_header(reader, "Lucene41PostingsWriterTerms", 0, 1)?;
    let _block_size = reader.read_variable_int()?;
    let length = reader.length();
    reader.seek(length.saturating_sub(8))?;
    let directory = reader.read_long()?;
    reader.seek(u64::try_from(directory).unwrap_or(u64::MAX))?;
    let count = read_variable_length(reader)?;
    for _ in 0..count {
        let number = reader.read_variable_int()?;
        let _term_count = read_variable_long(reader)?;
        let root_length = read_variable_length(reader)?;
        let root_code = reader.read_exact(root_length)?;
        let listed = fields
            .by_number(number)
            .ok_or_else(|| block_failure(reader, "the terms dictionary lists an unknown field"))?;
        if has_frequencies(listed) {
            read_variable_long(reader)?;
        }
        read_variable_long(reader)?;
        reader.read_variable_int()?;
        let long_count = reader.read_variable_int()?;
        if number != field.info.number {
            continue;
        }
        let output = Bytes {
            bytes: &root_code,
            at: 0,
        }
        .variable_long()
        .ok_or_else(|| block_failure(reader, "an unreadable root code"))?;
        let root = u64::try_from(output).unwrap_or(0) >> 2;
        let long_count = usize::try_from(long_count)
            .ok()
            .filter(|&count| (1..=3).contains(&count))
            .ok_or_else(|| block_failure(reader, "invalid long count in terms dictionary"))?;
        let shape = TermShape {
            long_count,
            frequencies: has_frequencies(field),
            positions: has_positions(field),
            offsets: has_offsets(field),
        };
        return find_in_block(reader, root, 0, term, &shape);
    }
    Ok(None)
}

/// How a field's term metadata is shaped.
struct TermShape {
    long_count: usize,
    frequencies: bool,
    positions: bool,
    offsets: bool,
}

fn block_failure<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    details: &str,
) -> LuceneReadError {
    LuceneReadError::Malformed {
        file: reader.file_name().to_owned(),
        offset: reader.position().unwrap_or(0),
        details: details.to_owned(),
    }
}

/// One block of the dictionary, and its floor followers: each entry a
/// term or a sub-block under the block's prefix of `prefix_length` bytes,
/// all of which `term` shares.
fn find_in_block<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    mut block: u64,
    prefix_length: usize,
    term: &[u8],
    shape: &TermShape,
) -> LuceneResult<Option<FoundTerm>> {
    let mut depth = 0;
    loop {
        depth += 1;
        if depth > NAME_BOUND {
            return Err(block_failure(reader, "the dictionary's blocks do not end"));
        }
        reader.seek(block)?;
        let code = reader.read_variable_int()?;
        let entry_count = usize::try_from(code >> 1).unwrap_or(0);
        let last_in_floor = code & 1 == 1;
        let suffix_code = reader.read_variable_int()?;
        let is_leaf = suffix_code & 1 == 1;
        let suffixes = reader.read_exact(usize::try_from(suffix_code >> 1).unwrap_or(0))?;
        let statistics_length = read_variable_length(reader)?;
        let statistics = reader.read_exact(statistics_length)?;
        let metadata_length = read_variable_length(reader)?;
        let metadata = reader.read_exact(metadata_length)?;
        let block_end = reader.position()?;
        let walk = walk_block(&suffixes, entry_count, is_leaf, prefix_length, term, block)
            .ok_or_else(|| block_failure(reader, "a block's suffixes do not parse"))?;
        match walk {
            BlockVerdict::Term(ordinal) => {
                return decode_term(&statistics, &metadata, ordinal, shape)
                    .map(Some)
                    .ok_or_else(|| block_failure(reader, "a term's metadata does not parse"));
            }
            BlockVerdict::SubBlock {
                file_pointer,
                prefix,
            } => {
                return find_in_block(reader, file_pointer, prefix, term, shape);
            }
            BlockVerdict::Absent => {}
        }
        if last_in_floor {
            return Ok(None);
        }
        block = block_end;
    }
}

enum BlockVerdict {
    Term(usize),
    SubBlock { file_pointer: u64, prefix: usize },
    Absent,
}

/// Scans one block's suffixes for `term` or the sub-block whose prefix it
/// extends.
fn walk_block(
    suffixes: &[u8],
    entry_count: usize,
    is_leaf: bool,
    prefix_length: usize,
    term: &[u8],
    block: u64,
) -> Option<BlockVerdict> {
    let mut input = Bytes {
        bytes: suffixes,
        at: 0,
    };
    let mut ordinal = 0;
    let rest = term.get(prefix_length..)?;
    for _ in 0..entry_count {
        let code = input.variable_int()?;
        let (length, sub_block) = if is_leaf {
            (usize::try_from(code).ok()?, false)
        } else {
            (usize::try_from(code >> 1).ok()?, code & 1 == 1)
        };
        let suffix = input.take(length)?;
        if sub_block {
            let delta = u64::try_from(input.variable_long()?).ok()?;
            if rest.starts_with(suffix) && !suffix.is_empty() {
                return Some(BlockVerdict::SubBlock {
                    file_pointer: block.checked_sub(delta)?,
                    prefix: prefix_length + length,
                });
            }
        } else {
            if suffix == rest {
                return Some(BlockVerdict::Term(ordinal));
            }
            ordinal += 1;
        }
    }
    Some(BlockVerdict::Absent)
}

/// The statistics and metadata of the `ordinal`-th term of a block: the
/// pointers are deltas against the previous term, the first absolute.
fn decode_term(
    statistics: &[u8],
    metadata: &[u8],
    ordinal: usize,
    shape: &TermShape,
) -> Option<FoundTerm> {
    let mut statistics = Bytes {
        bytes: statistics,
        at: 0,
    };
    let mut metadata = Bytes {
        bytes: metadata,
        at: 0,
    };
    let mut document_start = 0u64;
    for at in 0..=ordinal {
        let document_frequency = statistics.variable_int()?;
        let total_term_frequency = if shape.frequencies {
            statistics
                .variable_long()?
                .checked_add(i64::from(document_frequency))?
        } else {
            -1
        };
        let mut longs = [0i64; 3];
        if shape.long_count == 0 || shape.long_count > longs.len() {
            return None;
        }
        for slot in longs.iter_mut().take(shape.long_count) {
            *slot = metadata.variable_long()?;
        }
        document_start = document_start.wrapping_add(u64::try_from(longs[0]).ok()?);
        let singleton = if document_frequency == 1 {
            Some(metadata.variable_int()?)
        } else {
            None
        };
        if shape.positions && total_term_frequency > BLOCK_SIZE as i64 {
            metadata.variable_long()?;
        }
        if document_frequency > BLOCK_SIZE as i32 {
            metadata.variable_long()?;
        }
        let _ = shape.offsets;
        if at == ordinal {
            return Some(FoundTerm {
                document_frequency,
                document_start,
                singleton,
            });
        }
    }
    None
}

/// The term's document numbers from `.doc`: whole packed blocks, then the
/// `VInt` tail.
fn read_documents<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    found: &FoundTerm,
    frequencies: bool,
) -> LuceneResult<Vec<i32>> {
    if let Some(document) = found.singleton {
        return Ok(vec![document]);
    }
    read_codec_header(reader, "Lucene41PostingsWriterDoc", 0, 1)?;
    // `ForUtil`'s table: per width, `PACKED` or `PACKED_SINGLE_BLOCK`,
    // which Lucene's `fastestFormatAndBits` gives 1, 2 and 4 bits.
    let file = reader.file_name().to_owned();
    let formats = ForUtilFormats::read(
        || reader.read_variable_int(),
        |details| LuceneReadError::Malformed {
            file: file.clone(),
            offset: 0,
            details,
        },
    )?;
    reader.seek(found.document_start)?;
    let total = usize::try_from(found.document_frequency).unwrap_or(0);
    let mut documents = Vec::with_capacity(total.min(1 << 20));
    let mut last = 0i32;
    while total - documents.len() >= BLOCK_SIZE {
        for delta in read_packed_block(reader, &formats)? {
            last = last.wrapping_add(delta);
            documents.push(last);
        }
        if frequencies {
            read_packed_block(reader, &formats)?;
        }
    }
    while documents.len() < total {
        let code = reader.read_variable_int()?;
        let delta = if frequencies {
            if code & 1 == 0 {
                reader.read_variable_int()?;
            }
            ((code as u32) >> 1) as i32
        } else {
            code
        };
        last = last.wrapping_add(delta);
        documents.push(last);
    }
    Ok(documents)
}

/// `ForUtil.readBlock`: the all-equal escape, or 128 values at the width
/// the leading byte names, in the format the table gave it.
fn read_packed_block<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    formats: &ForUtilFormats,
) -> LuceneResult<[i32; BLOCK_SIZE]> {
    let width = reader.read_byte()?;
    let length = formats
        .encoded_length(width)
        .map_err(|details| block_failure(reader, &details))?;
    let mut values = [0; BLOCK_SIZE];
    let Some(length) = length else {
        values.fill(reader.read_variable_int()?);
        return Ok(values);
    };
    let bytes = reader.read_exact(length)?;
    formats.decode(width, &bytes, &mut values);
    Ok(values)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{FoundTerm, TermShape, decode_term, read_documents};
    use crate::index::lucene::codec::data_output::CodecOutput;
    use crate::index::lucene::read::Reader;

    #[test]
    fn decode_term_rejects_huge_long_count_and_ttf_overflow() {
        let shape = TermShape {
            long_count: usize::MAX,
            frequencies: false,
            positions: false,
            offsets: false,
        };
        assert!(decode_term(&[1], &[0], 0, &shape).is_none());

        let mut stats = CodecOutput::new(Vec::new());
        stats.write_vint(1).expect("doc freq");
        stats.write_vlong(i64::MAX).expect("ttf delta");
        let stats_bytes = stats.into_inner();
        let shape_freq = TermShape {
            long_count: 1,
            frequencies: true,
            positions: false,
            offsets: false,
        };
        assert!(decode_term(&stats_bytes, &[0, 0], 0, &shape_freq).is_none());
    }

    #[test]
    fn read_documents_uses_unsigned_shift_for_tail_doc_deltas() {
        let mut doc = CodecOutput::new(Vec::new());
        doc.write_header("Lucene41PostingsWriterDoc", 0)
            .expect("header");
        // ForUtil table: PackedInts version 1, then 32 FORMAT_PACKED entries.
        doc.write_vint(1).expect("packed ints version");
        for bits in 1..=32 {
            doc.write_vint(bits - 1).expect("format");
        }
        let doc_start = doc.position();
        // code = -1 as i32 (0xFFFF_FFFF): odd (no freq), unsigned >> 1 == i32::MAX
        doc.write_vint(-1).expect("code");
        let bytes = doc.into_inner();
        let mut reader = Reader::new(Cursor::new(&bytes), "_0.doc", bytes.len() as u64);
        let found = FoundTerm {
            document_frequency: 1,
            document_start: doc_start,
            singleton: None,
        };
        let docs = read_documents(&mut reader, &found, true).expect("reads");
        assert_eq!(docs, vec![i32::MAX]);
    }
}
