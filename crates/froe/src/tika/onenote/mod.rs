//! Tika 1.28.5's `OneNoteParser` (`org.apache.tika.parser.microsoft.onenote`):
//! `OneNote` section files, `application/onenote; format=one`.
//!
//! `OneNoteParser.parse` reads the whole stream, then the 1024-byte
//! [MS-ONESTORE] header (`OneNotePtr.deserializeHeader`):
//!
//! * a file shorter than the header's fields (296 bytes, or 1024 unless the
//!   header names the alternative packaging format) throws;
//! * with a nil `guidLegacyFileVersion` the file is [MS-ONESTORE]: the
//!   whole file node tree is read (`deserialize`), seventeen header
//!   fields become `onenote:` metadata, the tree is walked (`walker`)
//!   and the authors and timestamps it found become metadata;
//! * otherwise a `guidFileFormat` of `{638DE92F-A6D4-4BC1-9A36-B3FC2511A5B7}`
//!   is the alternative (FSSHTTPB) packaging, which in the image either
//!   fails to link or falls back to a string dump (`legacy`);
//! * anything else throws `TikaException`.
//!
//! The metadata set before the walk precedes the first body event, so its
//! seventeen values are seventeen newlines of the XHTML head; the metadata
//! set after the walk counts only when the walk wrote nothing.

mod deserialize;
mod legacy;
mod properties;
mod store;
mod walker;

use std::collections::HashSet;

use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};
use deserialize::Deserializer;
use store::{ChunkReference, Cursor, Fault, FileNodeList, Outcome};
use walker::{Collected, Walker};

/// `OneNoteParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.microsoft.onenote.OneNoteParser";
/// The bytes of the header's fields before its 728 reserved bytes.
const HEADER_FIELDS: usize = 296;
/// The whole header.
const HEADER_SIZE: usize = 1024;
/// `{638DE92F-A6D4-4BC1-9A36-B3FC2511A5B7}` as the file stores it.
const ALTERNATIVE_PACKAGING: [u8; 16] = [
    0x2F, 0xE9, 0x8D, 0x63, 0xD4, 0xA6, 0xC1, 0x4B, 0x9A, 0x36, 0xB3, 0xFC, 0x25, 0x11, 0xA5, 0xB7,
];

/// The text the image's Tika writes for a `OneNote` section parsed as
/// `media_type` (`application/onenote; format=one`), with `metadata`
/// changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (any
/// malformed [MS-ONESTORE] structure, and every alternative-packaging file
/// whose packaging header is well formed); [`ExtractionError::Undecidable`]
/// for the inputs whose outcome in the image depends on its heap or stack
/// rather than on the bytes (or that never return).
pub fn parse_onenote(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    // `IOUtils.toByteArray` reads the whole stream first.
    document.bytes_read = content.len() as u64;
    match parse_document(content, document, options) {
        Ok(()) => document.end_document(),
        Err(Fault::Limit) => Err(Halt::WriteLimit),
        Err(Fault::Undecidable(cause, reason)) => Err(Halt::undecidable(cause, reason)),
        Err(Fault::Io(reason)) => Err(Halt::failed(format!("IOException: {reason}"))),
        Err(Fault::Thrown(reason)) => Err(Halt::failed(reason)),
    }
}

/// The body of `OneNoteParser.parse`, up to `endDocument`.
fn parse_document(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Outcome {
    let is_alternative = content.get(48..64) == Some(&ALTERNATIVE_PACKAGING[..]);
    if content.len() < HEADER_FIELDS || (!is_alternative && content.len() < HEADER_SIZE) {
        return Err(Fault::Io("End of stream reached earlier than expected"));
    }
    if content[32..48].iter().all(|&byte| byte == 0) {
        return one_store(content, document, options);
    }
    if !is_alternative {
        return Err(Fault::thrown(
            "TikaException: Invalid OneStore document - could not parse headers",
        ));
    }
    if legacy::reaches_ex_guid(content) {
        return Err(Fault::thrown(
            "java.lang.NoClassDefFoundError: \
             org/apache/poi/openxml4j/exceptions/InvalidOperationException",
        ));
    }
    legacy::dump_strings(content, document)
}

/// The [MS-ONESTORE] branch: the tree, the header metadata, the walk, the
/// walk's metadata.
fn one_store(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Outcome {
    let mut store = Deserializer::new(content);
    let mut root = FileNodeList::default();
    let root_reference = ChunkReference {
        start: field_i64(content, 172),
        count: field_u32(content, 180),
    };
    let mut cursor = Cursor::at_file(&store.file);
    cursor.reposition(&mut store.file, root_reference)?;
    store.file_node_list(cursor, &mut root, &mut Vec::new())?;
    set_header_metadata(content, document.metadata);
    let Deserializer {
        mut file, objects, ..
    } = store;
    let mut walker = Walker::new(document, &mut file, &root, &objects, options);
    walker.walk()?;
    let collected = std::mem::take(&mut walker.collected);
    set_walk_metadata(&collected, document.metadata);
    Ok(())
}

/// A little-endian unsigned 32-bit header field.
fn field_u32(content: &[u8], at: usize) -> i64 {
    i64::from(u32::from_le_bytes([
        content[at],
        content[at + 1],
        content[at + 2],
        content[at + 3],
    ]))
}

/// A little-endian 64-bit header field.
fn field_i64(content: &[u8], at: usize) -> i64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&content[at..at + 8]);
    i64::from_le_bytes(bytes)
}

/// The seventeen header fields `OneNoteParser` sets, as
/// `"0x" + Long.toHexString(value)`. Tika reads the legacy expected length
/// into `cbExpectedFileLength`, which the 64-bit length then replaces, so
/// `cbLegacyExpectedFileLength` is always 0.
fn set_header_metadata(content: &[u8], metadata: &mut Metadata) {
    let fields: [(&str, i64); 17] = [
        ("buildNumberCreated", field_u32(content, 280)),
        ("buildNumberLastWroteToFile", field_u32(content, 284)),
        ("buildNumberNewestWritten", field_u32(content, 292)),
        ("buildNumberOldestWritten", field_u32(content, 288)),
        ("cbExpectedFileLength", field_i64(content, 196)),
        ("cbFreeSpaceInFreeChunkList", field_i64(content, 204)),
        ("cbLegacyExpectedFileLength", 0),
        ("cbLegacyFreeSpaceInFreeChunkList", field_u32(content, 120)),
        ("crcName", field_u32(content, 144)),
        ("cTransactionsInLog", field_u32(content, 96)),
        ("ffvLastCodeThatWroteToThisFile", field_u32(content, 64)),
        (
            "ffvNewestCodeThatHasWrittenToThisFile",
            field_u32(content, 72),
        ),
        ("ffvOldestCodeThatMayReadThisFile", field_u32(content, 76)),
        (
            "ffvOldestCodeThatHasWrittenToThisFile",
            field_u32(content, 68),
        ),
        ("grfDebugLogFlags", field_u32(content, 252)),
        ("nFileVersionGeneration", field_i64(content, 228)),
        ("rgbPlaceholder", field_i64(content, 104)),
    ];
    for (name, value) in fields {
        metadata.set_name(&format!("onenote:{name}"), &format!("0x{:x}", value as u64));
    }
}

/// `TikaCoreProperties.CREATOR`'s names.
const CREATOR: &[&str] = &["dc:creator", "meta:author", "creator", "Author"];
/// `TikaCoreProperties.MODIFIED`'s names.
const MODIFIED: &[&str] = &[
    "dcterms:modified",
    "date",
    "meta:save-date",
    "Last-Save-Date",
    "modified",
    "Last-Modified",
];

/// The metadata `OneNoteParser` sets after the walk. The author sets are
/// Java `HashSet`s of the decoded strings: their values are written in
/// first-seen order rather than the set's, which changes no count.
fn set_walk_metadata(collected: &Collected, metadata: &mut Metadata) {
    let authors = distinct_authors(collected.authors.as_slice());
    if !authors.is_empty() {
        for name in CREATOR {
            set_values(metadata, name, &authors);
        }
    }
    for (name, raw) in [
        (
            "onenote:mostRecentAuthors",
            collected.most_recent_authors.as_slice(),
        ),
        (
            "onenote:originalAuthors",
            collected.original_authors.as_slice(),
        ),
    ] {
        let authors = distinct_authors(raw);
        if !authors.is_empty() {
            set_values(metadata, name, &authors);
        }
    }
    // `Instant.ofEpochMilli(creationTimestamp)` is never `Instant.MAX`.
    metadata.set_name(
        "onenote:creationTimestamp",
        &collected.creation_timestamp.to_string(),
    );
    if let Some(seconds) = collected.last_modified_timestamp {
        metadata.set_name(
            "onenote:lastModifiedTimestamp",
            &(seconds * 1000).to_string(),
        );
    }
    if collected.last_modified > i64::MIN {
        for name in MODIFIED {
            metadata.set_name(name, &collected.last_modified.to_string());
        }
    }
}

/// The distinct authors of one set, decoded as UTF-16LE (whose decoder
/// replaces every unpaired surrogate, so the strings are exact).
fn distinct_authors<T: AsRef<[u8]>>(raw: &[T]) -> Vec<String> {
    let mut authors = Vec::with_capacity(raw.len());
    let mut seen: HashSet<Vec<u16>> = HashSet::with_capacity(raw.len());
    for bytes in raw {
        let author = crate::tika::charsets::decode_fixed("UTF-16LE", bytes.as_ref());
        if seen.insert(author.clone()) {
            authors.push(String::from_utf16_lossy(&author));
        }
    }
    authors
}

/// `Metadata.set(Property, String[])` for a simple property.
fn set_values(metadata: &mut Metadata, name: &str, values: &[String]) {
    metadata.remove(name);
    for value in values {
        metadata.add_name(name, value);
    }
}

#[cfg(test)]
mod tests {
    use super::parse_onenote;
    use crate::java_charset::JdkCharsets;
    use crate::tika::{ExtractionError, Metadata, Options, Undecidable};

    const LIST_MAGIC: u64 = 0xA456_7AB1_F5F7_F4C4;
    const FOOTER_MAGIC: u64 = 0x8BC2_15C3_8233_BA4B;

    #[test]
    fn fifty_level_file_node_list_dag_halts_with_undecidable_heap() {
        const LEVELS: usize = 50;
        const HEADER_SIZE: usize = 1024;
        const INTERNAL_SIZE: usize = 100;
        const LEAF_SIZE: usize = 36;

        let mut bytes = vec![0_u8; HEADER_SIZE];
        let offset_of = |level: usize| -> u32 { (HEADER_SIZE + level * INTERNAL_SIZE) as u32 };
        let size_of = |level: usize| -> u32 {
            if level + 1 == LEVELS {
                LEAF_SIZE as u32
            } else {
                INTERNAL_SIZE as u32
            }
        };
        bytes[172..180].copy_from_slice(&i64::from(offset_of(0)).to_le_bytes());
        bytes[180..184].copy_from_slice(&size_of(0).to_le_bytes());

        for level in 0..LEVELS {
            bytes.extend_from_slice(&LIST_MAGIC.to_le_bytes());
            bytes.extend_from_slice(&0x10_u32.to_le_bytes());
            bytes.extend_from_slice(&0_u32.to_le_bytes());
            if level + 1 < LEVELS {
                let target_start = offset_of(level + 1);
                let target_count = size_of(level + 1);
                let node_header: u32 = 0x08 | (32 << 10) | (1 << 23) | (2 << 27) | (1 << 31);
                for _ in 0..2 {
                    bytes.extend_from_slice(&node_header.to_le_bytes());
                    bytes.extend_from_slice(&target_start.to_le_bytes());
                    bytes.extend_from_slice(&target_count.to_le_bytes());
                    bytes.extend_from_slice(&[0_u8; 20]); // ExtendedGuid
                }
            }
            // Footer: ChunkReference::NIL (64x32) + FOOTER_MAGIC
            bytes.extend_from_slice(&(-1_i64).to_le_bytes());
            bytes.extend_from_slice(&0_u32.to_le_bytes());
            bytes.extend_from_slice(&FOOTER_MAGIC.to_le_bytes());
        }

        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse_onenote(
            &bytes,
            "application/onenote; format=one",
            &mut metadata,
            options,
        )
        .unwrap_err();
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
    fn distinct_authors_deduplicates_thousands_preserving_insertion_order() {
        const DISTINCT: usize = 10_000;
        let mut raw = Vec::with_capacity(DISTINCT + 500);
        let mut expected = Vec::with_capacity(DISTINCT + 1);
        for i in (0..DISTINCT).rev() {
            let name = format!("Author-{i:05}");
            let bytes: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            raw.push(bytes);
            expected.push(name);
        }
        // Add duplicates and two distinct invalid surrogate sequences that both
        // decode to U+FFFD so decoded deduplication is also verified.
        raw.push(raw[0].clone());
        raw.push(raw[DISTINCT / 2].clone());
        raw.push(vec![0x00, 0xD8]);
        raw.push(vec![0x01, 0xD8]);
        expected.push("\u{FFFD}".to_owned());

        let got = super::distinct_authors(&raw);
        assert_eq!(got, expected);
    }
}
