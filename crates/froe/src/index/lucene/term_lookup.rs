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
//! The formats are the writer's own, read back (`lucene-4-7-codec.md`):
//! the `segments_N` and `.si` readers of [`super::segments`], compound
//! files through [`super::compound`], `Lucene46FieldInfos` (§4), the
//! block-tree terms dictionary walked from its root block without the
//! `.tip` transducer (§7), `Lucene41` postings (§6), `Lucene40` live
//! documents and stored fields (§5) — or, in a `Lucene46` segment,
//! `Lucene41`'s compressed stored fields, with postings under the
//! per-field `_Lucene41_0` suffix, and in a `compressingCodec` one its
//! Deflate-compressed chunks. Every length is checked against the file
//! before anything is allocated.

use std::io::{Read, Seek, SeekFrom};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::codec_header::read_codec_header;
use crate::index::lucene::compound::{CompoundTableOfContents, read_table_of_contents};
use crate::index::lucene::directory::{OakDirectory, OakIndexFile};
use crate::index::lucene::read::{LuceneReadError, LuceneResult, Reader};
use crate::index::lucene::segments::{SegmentEntry, generation_from_commit_file_name};
use crate::index::{IndexError, IndexResult};

pub(crate) mod compressed;

/// `FieldNames.PATH`: the stored field every Oak document carries.
const PATH_FIELD: &str = ":path";

/// `Lucene41PostingsFormat.BLOCK_SIZE`.
const BLOCK_SIZE: usize = 128;

/// The longest term or field name read.
const NAME_BOUND: usize = 64 * 1024;

/// A source a [`Reader`] can stand on.
trait ReadSeek: Read + Seek {}
impl<Source: Read + Seek> ReadSeek for Source {}

type FileReader<'file> = Reader<Box<dyn ReadSeek + 'file>>;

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
    let Some(commit_name) = directory
        .file_names()
        .iter()
        .filter(|name| super::segments::is_commit_file_name(name))
        .max_by_key(|name| generation_from_commit_file_name(name))
        .cloned()
    else {
        return Ok(Vec::new());
    };
    let commit = super::check::read_commit(&directory, &commit_name).map_err(malformed)?;
    let mut paths = Vec::new();
    for segment in &commit.segments {
        if paths.len() >= limit {
            break;
        }
        let files = SegmentFiles::open(&directory, segment)?;
        let found = files
            .paths_for_term(
                &directory,
                segment,
                field,
                term.as_bytes(),
                limit - paths.len(),
            )
            .map_err(|error| lucene_failure(&error))?;
        paths.extend(found);
    }
    Ok(paths)
}

fn malformed(details: String) -> IndexError {
    IndexError::Record(crate::Error::InvalidFormat { details })
}

fn lucene_failure(error: &LuceneReadError) -> IndexError {
    malformed(error.to_string())
}

/// A window over a compound file's entry.
struct Window<Source> {
    source: Source,
    start: u64,
    length: u64,
    position: u64,
}

impl<Source: Read + Seek> Read for Window<Source> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.length.saturating_sub(self.position);
        let wanted = buffer
            .len()
            .min(usize::try_from(remaining).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        self.source
            .seek(SeekFrom::Start(self.start + self.position))?;
        let read = self.source.read(&mut buffer[..wanted])?;
        self.position += read as u64;
        Ok(read)
    }
}

impl<Source: Read + Seek> Seek for Window<Source> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        match target {
            Some(target) if target <= self.length => {
                self.position = target;
                Ok(target)
            }
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seeking outside a compound file entry",
            )),
        }
    }
}

/// One segment's files: loose in the directory, or inside its `.cfs`.
struct SegmentFiles<'provider> {
    loose: Vec<(String, OakIndexFile<'provider>)>,
    compound: Option<(OakIndexFile<'provider>, CompoundTableOfContents)>,
}

impl<'provider> SegmentFiles<'provider> {
    fn open(directory: &OakDirectory<'provider>, segment: &SegmentEntry) -> IndexResult<Self> {
        if segment.info.compound {
            let entries = directory.file(&format!("{}.cfe", segment.name))?;
            let data = directory.file(&format!("{}.cfs", segment.name))?;
            let mut reader = Reader::new(
                entries.reader(),
                format!("{}.cfe", segment.name),
                entries.length(),
            );
            let contents = read_table_of_contents(
                &mut reader,
                i64::try_from(data.length()).unwrap_or(i64::MAX),
            )
            .map_err(|error| lucene_failure(&error))?;
            return Ok(Self {
                loose: Vec::new(),
                compound: Some((data, contents)),
            });
        }
        let mut loose = Vec::new();
        for name in &segment.info.files {
            loose.push((name.clone(), directory.file(name)?));
        }
        Ok(Self {
            loose,
            compound: None,
        })
    }

    /// The segment's file with `extension`.
    fn open_file(&self, extension: &str) -> LuceneResult<FileReader<'_>> {
        let suffix = format!(".{extension}");
        if let Some((data, contents)) = &self.compound {
            let entry = contents
                .entries
                .iter()
                .find(|entry| entry.name.ends_with(&suffix))
                .ok_or_else(|| missing(extension))?;
            let window = Window {
                source: data.reader(),
                start: u64::try_from(entry.offset).unwrap_or(0),
                length: u64::try_from(entry.length).unwrap_or(0),
                position: 0,
            };
            let length = window.length;
            return Ok(Reader::new(Box::new(window), entry.name.clone(), length));
        }
        let (name, file) = self
            .loose
            .iter()
            .find(|(name, _)| name.ends_with(&suffix))
            .ok_or_else(|| missing(extension))?;
        Ok(Reader::new(
            Box::new(file.reader()),
            name.clone(),
            file.length(),
        ))
    }

    fn paths_for_term(
        &self,
        directory: &OakDirectory<'_>,
        segment: &SegmentEntry,
        field: &str,
        term: &[u8],
        limit: usize,
    ) -> LuceneResult<Vec<String>> {
        let fields = read_field_infos(&mut self.open_file("fnm")?)?;
        let Some(field_info) = fields.iter().find(|info| info.name == field) else {
            return Ok(Vec::new());
        };
        let Some(found) = find_term(&mut self.open_file("tim")?, &fields, field_info, term)? else {
            return Ok(Vec::new());
        };
        let documents = read_documents(
            &mut self.open_file("doc")?,
            &found,
            field_info.has_frequencies(),
        )?;
        let live = match segment.deletions_file_name() {
            Some(name) => {
                let file = directory
                    .file(&name)
                    .map_err(|error| source_failure(&name, &error))?;
                Some(read_live_documents(&mut Reader::new(
                    file.reader(),
                    name.clone(),
                    file.length(),
                ))?)
            }
            None => None,
        };
        let Some(path_number) = fields
            .iter()
            .find(|info| info.name == PATH_FIELD)
            .map(|info| info.number)
        else {
            return Ok(Vec::new());
        };
        if let Some(chunks) = compressed::StoredChunks::of_codec(&segment.codec_name) {
            let live_documents: Vec<i32> = documents
                .into_iter()
                .filter(|document| live.as_ref().is_none_or(|live| is_live(live, *document)))
                .collect();
            let texts = compressed::stored_texts(
                chunks,
                &mut self.open_file("fdt")?,
                &live_documents,
                path_number,
            )?;
            return Ok(live_documents
                .iter()
                .filter_map(|document| texts.get(document).cloned())
                .take(limit)
                .collect());
        }
        let mut index = self.open_file("fdx")?;
        let mut data = self.open_file("fdt")?;
        read_codec_header(&mut index, "Lucene40StoredFieldsIndex", 0, 0)?;
        read_codec_header(&mut data, "Lucene40StoredFieldsData", 0, 0)?;
        let index_start = index.position()?;
        let mut paths = Vec::new();
        for document in documents {
            if paths.len() >= limit {
                break;
            }
            if live.as_ref().is_some_and(|live| !is_live(live, document)) {
                continue;
            }
            index.seek(index_start + 8 * u64::from(document.unsigned_abs()))?;
            let pointer = index.read_long()?;
            data.seek(u64::try_from(pointer).unwrap_or(u64::MAX))?;
            if let Some(path) = stored_text(&mut data, path_number)? {
                paths.push(path);
            }
        }
        Ok(paths)
    }
}

fn missing(extension: &str) -> LuceneReadError {
    LuceneReadError::Source {
        file: format!("*.{extension}"),
        details: "the segment has no such file".to_owned(),
    }
}

fn source_failure(name: &str, error: &IndexError) -> LuceneReadError {
    LuceneReadError::Source {
        file: name.to_owned(),
        details: error.to_string(),
    }
}

/// One field of `.fnm`.
struct FieldInfo {
    name: String,
    number: i32,
    /// The index-option bits.
    bits: u8,
}

impl FieldInfo {
    /// Anything but `DOCS_ONLY` (`OMIT_TERM_FREQ_AND_POSITIONS`).
    const fn has_frequencies(&self) -> bool {
        self.bits & 0x40 == 0
    }

    /// Positions are stored unless omitted.
    const fn has_positions(&self) -> bool {
        self.bits & 0xC0 == 0
    }

    const fn has_offsets(&self) -> bool {
        self.has_positions() && self.bits & 0x4 != 0
    }
}

/// `Lucene46FieldInfosReader`.
fn read_field_infos<Source: Read + Seek>(
    reader: &mut Reader<Source>,
) -> LuceneResult<Vec<FieldInfo>> {
    read_codec_header(reader, "Lucene46FieldInfos", 0, 1)?;
    let count = read_variable_length(reader)?;
    let mut fields = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let name = reader.read_string(NAME_BOUND)?;
        let number = reader.read_variable_int()?;
        let bits = reader.read_byte()?;
        let _doc_values = reader.read_byte()?;
        let _generation = reader.read_long()?;
        let _attributes = reader.read_string_map(NAME_BOUND)?;
        fields.push(FieldInfo { name, number, bits });
    }
    Ok(fields)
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
    fields: &[FieldInfo],
    field: &FieldInfo,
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
            .iter()
            .find(|info| info.number == number)
            .ok_or_else(|| block_failure(reader, "the terms dictionary lists an unknown field"))?;
        if listed.has_frequencies() {
            read_variable_long(reader)?;
        }
        read_variable_long(reader)?;
        reader.read_variable_int()?;
        let long_count = reader.read_variable_int()?;
        if number != field.number {
            continue;
        }
        let output = Bytes {
            bytes: &root_code,
            at: 0,
        }
        .variable_long()
        .ok_or_else(|| block_failure(reader, "an unreadable root code"))?;
        let root = u64::try_from(output).unwrap_or(0) >> 2;
        let shape = TermShape {
            long_count: usize::try_from(long_count).unwrap_or(0),
            frequencies: field.has_frequencies(),
            positions: field.has_positions(),
            offsets: field.has_offsets(),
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
            statistics.variable_long()? + i64::from(document_frequency)
        } else {
            -1
        };
        let mut longs = Vec::with_capacity(shape.long_count);
        for _ in 0..shape.long_count {
            longs.push(metadata.variable_long()?);
        }
        document_start = document_start.wrapping_add(u64::try_from(*longs.first()?).ok()?);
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
    let _packed_version = reader.read_variable_int()?;
    // `ForUtil`'s table: per width, `PACKED` (0) or `PACKED_SINGLE_BLOCK`
    // (1), which Lucene's `fastestFormatAndBits` gives 1, 2 and 4 bits.
    let mut single_block = [false; 33];
    for (bits, single) in single_block.iter_mut().enumerate().skip(1) {
        let code = reader.read_variable_int()?;
        if code >> 5 > 1 || (code & 31) + 1 != bits as i32 || (code >> 5 == 1 && 64 % bits != 0) {
            return Err(block_failure(
                reader,
                "a postings block format other than PACKED or PACKED_SINGLE_BLOCK",
            ));
        }
        *single = code >> 5 == 1;
    }
    reader.seek(found.document_start)?;
    let total = usize::try_from(found.document_frequency).unwrap_or(0);
    let mut documents = Vec::with_capacity(total.min(1 << 20));
    let mut last = 0i32;
    while total - documents.len() >= BLOCK_SIZE {
        for delta in read_packed_block(reader, &single_block)? {
            last = last.wrapping_add(delta);
            documents.push(last);
        }
        if frequencies {
            read_packed_block(reader, &single_block)?;
        }
    }
    while documents.len() < total {
        let code = reader.read_variable_int()?;
        let delta = if frequencies {
            if code & 1 == 0 {
                reader.read_variable_int()?;
            }
            code >> 1
        } else {
            code
        };
        last = last.wrapping_add(delta);
        documents.push(last);
    }
    Ok(documents)
}

/// `ForUtil.readBlock`: the all-equal escape, or 128 values packed most
/// significant bit first — or, at a width the table gave
/// `PACKED_SINGLE_BLOCK`, whole big-endian longs of `64 / bits` values,
/// the first in the low bits.
fn read_packed_block<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    single_block: &[bool; 33],
) -> LuceneResult<Vec<i32>> {
    let bits = usize::from(reader.read_byte()?);
    if bits == 0 {
        let value = reader.read_variable_int()?;
        return Ok(vec![value; BLOCK_SIZE]);
    }
    if bits > 32 {
        return Err(block_failure(reader, "a packed block wider than 32 bits"));
    }
    if single_block[bits] {
        let per_long = 64 / bits;
        let bytes = reader.read_exact(BLOCK_SIZE.div_ceil(per_long) * 8)?;
        let mask = (1u64 << bits) - 1;
        let mut values = Vec::with_capacity(BLOCK_SIZE);
        for chunk in bytes.chunks_exact(8) {
            let long = u64::from_be_bytes(chunk.try_into().expect("eight bytes"));
            for at in 0..per_long {
                if values.len() < BLOCK_SIZE {
                    values.push(((long >> (at * bits)) & mask) as i32);
                }
            }
        }
        return Ok(values);
    }
    let bytes = reader.read_exact(BLOCK_SIZE * bits / 8)?;
    let mut values = Vec::with_capacity(BLOCK_SIZE);
    let mut bit = 0usize;
    for _ in 0..BLOCK_SIZE {
        let mut value = 0u32;
        for _ in 0..bits {
            let set = bytes[bit / 8] & (0x80 >> (bit % 8)) != 0;
            value = (value << 1) | u32::from(set);
            bit += 1;
        }
        values.push(value as i32);
    }
    Ok(values)
}

/// `Lucene40LiveDocsFormat`'s `BitVector`: a bit per document, set when it
/// is live, whole or as cleared d-gaps.
fn read_live_documents<Source: Read + Seek>(reader: &mut Reader<Source>) -> LuceneResult<Vec<u8>> {
    let first = reader.read_int()?;
    let size = if first == -2 {
        // `CodecUtil.checkHeader`: the magic, then the codec's name and
        // version.
        let offset = reader.position()?;
        let magic = reader.read_int()?;
        let name = reader.read_string(NAME_BOUND)?;
        let _version = reader.read_int()?;
        if magic != crate::index::lucene::CODEC_MAGIC || name != "BitVector" {
            return Err(LuceneReadError::Malformed {
                file: reader.file_name().to_owned(),
                offset,
                details: format!("a deletions file of codec {name}"),
            });
        }
        reader.read_int()?
    } else {
        first
    };
    if size == -1 {
        let size = usize::try_from(reader.read_int()?).unwrap_or(0);
        let count = usize::try_from(reader.read_int()?).unwrap_or(0);
        let byte_count = size.div_ceil(8);
        if byte_count as u64 > reader.length().saturating_mul(1 << 12) {
            return Err(block_failure(reader, "an implausible deletions size"));
        }
        let mut bits = vec![0xFFu8; byte_count];
        let mut cleared = size.saturating_sub(count);
        let mut last = 0usize;
        while cleared > 0 {
            last += usize::try_from(reader.read_variable_int()?).unwrap_or(0);
            let byte = reader.read_byte()?;
            *bits
                .get_mut(last)
                .ok_or_else(|| block_failure(reader, "a d-gap past the end"))? = byte;
            cleared = cleared.saturating_sub(8 - byte.count_ones() as usize);
        }
        return Ok(bits);
    }
    let size = usize::try_from(size).unwrap_or(0);
    let _count = reader.read_int()?;
    reader.read_exact(size.div_ceil(8))
}

fn is_live(bits: &[u8], document: i32) -> bool {
    let document = usize::try_from(document).unwrap_or(usize::MAX);
    bits.get(document / 8)
        .is_some_and(|byte| byte & (1 << (document % 8)) != 0)
}

/// One document's stored fields in `.fdt`, returning the text of field
/// `number`.
fn stored_text<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    number: i32,
) -> LuceneResult<Option<String>> {
    let count = read_variable_length(reader)?;
    let mut found = None;
    for _ in 0..count {
        let field = reader.read_variable_int()?;
        let bits = reader.read_byte()?;
        match bits >> 3 {
            0 => {
                let length = read_variable_length(reader)?;
                let bytes = reader.read_exact(length)?;
                if field == number && bits & 0x2 == 0 && found.is_none() {
                    found = Some(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
            1 | 3 => {
                reader.read_int()?;
            }
            2 | 4 => {
                reader.read_long()?;
            }
            _ => return Err(block_failure(reader, "a stored field of an unknown kind")),
        }
    }
    Ok(found)
}
