//! The shared helpers of this module's tests, and the tests that read
//! whole segments: Lucene 4.7.2's own files checked against the plan 0009
//! whole-segment decoder, whole indexes froe writes under each codec (the
//! flat files and the `_Lucene45_0` suffix), and corrupt bytes. The
//! encoding tests live with their readers, in `norms`, `numeric` and
//! `sorted`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use super::{DocValuesReader, Lucene45Producer, NormsReader};
use crate::SortedPasses;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::codec::data_output::CodecOutput;
use crate::index::lucene::codec::doc_values::{
    DictionaryRecord, DocValuesConsumer, NumericRecord, OrdinalRecord, SetOrdinalRecord,
};
use crate::index::lucene::codec::field_infos::DocValuesType;
use crate::index::lucene::codec::norms::norm_byte;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::search::api::{
    BinaryValues, NO_MORE_ORDS, NumericValues, SearchError, SortedSetValues, SortedValues,
};
use crate::index::lucene::search::reader::segment::field_infos::FieldInfos;
use crate::index::lucene::search::reader::segment::tests::fixture;
use crate::index::lucene::search::reader::segment::{
    CompositeSegments, MemoryDirectory, SegmentReader,
};
use crate::index::lucene::segment_reader::{DecodedDocValues, IndexFiles};
use crate::index::lucene::writer::{
    DocValue, Document, Field, LuceneIndexWriter, SegmentCodec, StoredValue, Token,
};

// ---------------------------------------------------------------------------
// Helpers.

/// A producer over the files `write` gives a consumer of `documents`.
pub(super) fn produce(
    documents: i32,
    write: impl FnOnce(&mut DocValuesConsumer<Vec<u8>>),
) -> Lucene45Producer {
    let mut consumer =
        DocValuesConsumer::new(Vec::new(), Vec::new(), i64::from(documents)).expect("open");
    write(&mut consumer);
    let files = consumer.finish().expect("finish");
    Lucene45Producer::read(
        "_0.dvm",
        &files.metadata,
        "_0.dvd".to_owned(),
        files.data,
        documents,
    )
    .expect("the producer reads what the consumer wrote")
}

pub(super) fn numeric_records(values: &[Option<i64>]) -> SortedPasses<NumericRecord> {
    SortedPasses::from_sorted_records(
        values
            .iter()
            .enumerate()
            .map(|(document, value)| NumericRecord {
                document: document as i32,
                value: *value,
            })
            .collect(),
    )
}

pub(super) fn dictionary(values: &[Vec<u8>]) -> SortedPasses<DictionaryRecord> {
    SortedPasses::from_sorted_records(
        values
            .iter()
            .enumerate()
            .map(|(ordinal, value)| DictionaryRecord {
                ordinal: ordinal as i64,
                value: value.clone(),
            })
            .collect(),
    )
}

pub(super) fn ordinals(values: &[i64]) -> SortedPasses<OrdinalRecord> {
    SortedPasses::from_sorted_records(
        values
            .iter()
            .enumerate()
            .map(|(document, ordinal)| OrdinalRecord {
                document: document as i32,
                ordinal: *ordinal,
            })
            .collect(),
    )
}

pub(super) fn set_ordinals(sets: &[Vec<i64>]) -> SortedPasses<SetOrdinalRecord> {
    SortedPasses::from_sorted_records(
        sets.iter()
            .enumerate()
            .flat_map(|(document, set)| {
                set.iter().map(move |ordinal| SetOrdinalRecord {
                    document: document as i32,
                    ordinal: *ordinal,
                })
            })
            .collect(),
    )
}

/// `lookupTerm`'s answer over a sorted dictionary.
pub(super) fn expected_lookup(dictionary: &[Vec<u8>], key: &[u8]) -> i64 {
    match dictionary.binary_search_by(|value| value.as_slice().cmp(key)) {
        Ok(at) => at as i64,
        Err(at) => -(at as i64) - 1,
    }
}

/// Keys around every value of `dictionary`: each value, a byte less and
/// more, and the extremes.
pub(super) fn probe_keys(dictionary: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut keys = vec![Vec::new(), vec![0xff; 40], vec![0]];
    for value in dictionary {
        keys.push(value.clone());
        let mut longer = value.clone();
        longer.push(0);
        keys.push(longer);
        if let Some((last, head)) = value.split_last() {
            let mut lower = head.to_vec();
            lower.push(last.wrapping_sub(1));
            keys.push(lower);
            keys.push(head.to_vec());
        }
    }
    keys
}

/// A document's ordinals, at most `bound` of them.
pub(super) fn ords_of(values: &mut dyn SortedSetValues, doc: i32, bound: usize) -> Vec<i64> {
    values.set_document(doc).expect("set the document");
    let mut ords = Vec::new();
    while ords.len() < bound {
        let ord = values.next_ord().expect("an ordinal");
        if ord == NO_MORE_ORDS {
            break;
        }
        ords.push(ord);
    }
    ords
}

// ---------------------------------------------------------------------------
// Lucene's own files.

/// `DvTable.value(d)` of `fixtures/lucene-4-7-table-compressed`.
fn table_fixture_value(d: i64) -> Option<i64> {
    if d % 7 == 3 {
        return None;
    }
    let r = (d * 37) % 230;
    Some(if r < 20 {
        ((r + 1) << 32) | (r + 1)
    } else if r < 45 {
        64 * (r - 19)
    } else if r < 60 {
        -(r * 1_000_003)
    } else {
        r * r * 7919 - 123_456_789
    })
}

/// Lucene 4.7.2's own `TABLE_COMPRESSED` field, its table in `HashSet`
/// order, through the `_Lucene45_0` files.
#[test]
fn lucene_s_table_compressed_field_reads_back() {
    let directory = fixture("lucene-4-7-table-compressed");
    let producer = Lucene45Producer::read(
        "_0_Lucene45_0.dvm",
        &directory.files["_0_Lucene45_0.dvm"],
        "_0_Lucene45_0.dvd".to_owned(),
        directory.files["_0_Lucene45_0.dvd"].clone(),
        700,
    )
    .expect("Lucene's files read");
    let numeric = producer.numeric(0).expect("field 0");
    let mut with = producer
        .docs_with_field(0, DocValuesType::Numeric)
        .expect("the bits");
    for doc in 0..700 {
        let expected = table_fixture_value(i64::from(doc));
        assert_eq!(
            numeric.get(doc).expect("a value"),
            expected.unwrap_or(0),
            "document {doc}"
        );
        assert_eq!(with.get(doc).expect("a bit"), expected.is_some());
    }
}

/// `segment_reader`'s whole-segment decode, the plan 0009 reader.
struct Oracle<'a>(&'a MemoryDirectory);

impl IndexFiles for Oracle<'_> {
    fn read_file(&self, name: &str) -> crate::error::Result<Vec<u8>> {
        self.0
            .files
            .get(name)
            .cloned()
            .ok_or_else(|| crate::Error::InvalidFormat {
                details: format!("no file {name}"),
            })
    }
}

/// How many fields of each kind a comparison covered.
#[derive(Default, Debug)]
struct Covered {
    norms: usize,
    numeric: usize,
    sorted: usize,
    sorted_set: usize,
}

/// Every norm and doc value of `leaf` equals the plan 0009 decode.
fn assert_leaf_matches_oracle(
    directory: &MemoryDirectory,
    leaf: &SegmentReader<'_>,
    covered: &mut Covered,
) {
    let oracle =
        crate::index::lucene::segment_reader::SegmentFiles::open(&Oracle(directory), leaf.entry())
            .expect("the oracle opens the segment");
    let infos = leaf.field_infos();
    let norms = NormsReader::open(leaf).expect("the norms open");
    let expected_norms = oracle.norms().expect("the oracle's norms");
    for field in infos.iter() {
        let values = norms
            .as_ref()
            .map(|norms| norms.norms(infos, &field.info.name).expect("norms"));
        match (values.flatten(), expected_norms.get(&field.info.number)) {
            (Some(values), Some(expected)) => {
                covered.norms += 1;
                for (doc, byte) in expected.iter().enumerate() {
                    assert_eq!(
                        values.get(doc as i32).expect("a norm"),
                        i64::from(*byte as i8)
                    );
                }
            }
            (None, None) => {}
            (got, want) => panic!(
                "field {} of {}: norms {} where the oracle has {}",
                field.info.name,
                leaf.name(),
                got.is_some(),
                want.is_some()
            ),
        }
    }
    let reader = DocValuesReader::open(leaf).expect("the doc values open");
    let expected = oracle.doc_values().expect("the oracle's doc values");
    for field in infos.iter() {
        let name = &field.info.name;
        match expected.get(&field.info.number) {
            None => assert!(DocValuesReader::doc_values_type(infos, name).is_none()),
            Some(DecodedDocValues::Numeric(values)) => {
                covered.numeric += 1;
                let numeric = reader
                    .numeric(infos, name)
                    .expect("numeric")
                    .expect("a field");
                let mut with = reader
                    .docs_with_field(infos, name)
                    .expect("bits")
                    .expect("bits");
                for (doc, value) in values.iter().enumerate() {
                    assert_eq!(
                        numeric.get(doc as i32).expect("a value"),
                        value.unwrap_or(0)
                    );
                    assert_eq!(with.get(doc as i32).expect("a bit"), value.is_some());
                }
                assert!(
                    reader
                        .sorted(infos, name)
                        .expect("the wrong type")
                        .is_none()
                );
            }
            Some(DecodedDocValues::Sorted(values)) => {
                covered.sorted += 1;
                let sorted = reader
                    .sorted(infos, name)
                    .expect("sorted")
                    .expect("a field");
                for (doc, value) in values.iter().enumerate() {
                    let ord = sorted.ord(doc as i32).expect("an ordinal");
                    match value {
                        None => assert_eq!(ord, -1),
                        Some(bytes) => {
                            assert_eq!(&sorted.lookup_ord(ord).expect("a value"), bytes);
                            assert_eq!(sorted.lookup_term(bytes).expect("a lookup"), ord);
                        }
                    }
                }
                assert!(
                    reader
                        .numeric(infos, name)
                        .expect("the wrong type")
                        .is_none()
                );
            }
            Some(DecodedDocValues::SortedSet(values)) => {
                covered.sorted_set += 1;
                let mut set = reader
                    .sorted_set(infos, name)
                    .expect("sorted set")
                    .expect("a field");
                for (doc, expected) in values.iter().enumerate() {
                    let read: Vec<Vec<u8>> = ords_of(set.as_mut(), doc as i32, 1000)
                        .into_iter()
                        .map(|ord| set.lookup_ord(ord).expect("a value"))
                        .collect();
                    assert_eq!(&read, expected, "{name} document {doc}");
                }
            }
        }
    }
}

/// Every Lucene-written fixture index: Oak's `oakCodec` sample, the
/// `Lucene46` and `compressingCodec` ones, and Lucene's
/// incremental sessions — norms and doc values equal the plan 0009
/// decoder's, leaf by leaf.
#[test]
fn lucene_s_own_indexes_read_as_the_whole_segment_decoder_reads_them() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut directories = vec![
        "lucene-4-7-sample-index".to_owned(),
        "lucene-4-7-lucene46-codec".to_owned(),
        "lucene-4-7-compressing-codec".to_owned(),
    ];
    for session in ["basic", "dvtype", "fieldorder", "merge", "ram/ahead"] {
        let Ok(entries) = std::fs::read_dir(root.join("lucene-incremental").join(session)) else {
            continue;
        };
        for entry in entries {
            let entry = entry.expect("an entry");
            if entry.path().is_dir() {
                directories.push(format!(
                    "lucene-incremental/{session}/{}",
                    entry.file_name().to_string_lossy()
                ));
            }
        }
    }
    let mut covered = Covered::default();
    let mut leaves = 0;
    for name in &directories {
        let directory = fixture(name);
        let Ok(Some(composite)) = CompositeSegments::open(&directory) else {
            continue;
        };
        for leaf in composite.leaves() {
            leaves += 1;
            assert_leaf_matches_oracle(&directory, leaf, &mut covered);
        }
    }
    assert!(leaves > 50, "{leaves} leaves");
    // No Lucene fixture index carries a sorted set or a suffixed doc-values
    // field; froe's own indexes and the table fixture cover those.
    assert!(
        covered.norms > 300 && covered.numeric > 40 && covered.sorted > 40,
        "{covered:?}"
    );
}

// ---------------------------------------------------------------------------
// Whole indexes froe writes.

/// A directory that keeps what the writer gives it.
#[derive(Default)]
struct Collected(BTreeMap<String, Vec<u8>>);

impl SegmentDirectory for Collected {
    fn write_file(
        &mut self,
        name: &str,
        write: &mut dyn FnMut(&mut dyn Write) -> crate::error::Result<()>,
    ) -> crate::error::Result<()> {
        let mut bytes = Vec::new();
        write(&mut bytes)?;
        self.0.insert(name.to_owned(), bytes);
        Ok(())
    }
}

/// A field carrying only a doc value.
fn doc_value(name: &str, value: DocValue) -> Field {
    let mut field = Field::stored(name, StoredValue::Integer(0));
    field.stored = None;
    field.doc_value = Some(value);
    field
}

/// How many `:fulltext` tokens document `index` carries; `None` for none.
fn fulltext_tokens(index: i32) -> Option<u32> {
    (index % 11 != 5).then_some(1 + index as u32 % 9)
}

/// Document `index` of [`written`].
fn document(index: i32) -> Document {
    let path = format!("/content/{index}");
    let mut path_field = Field::indexed(
        ":path",
        IndexOptions::Documents,
        vec![Token::new(
            path.as_bytes().to_vec(),
            1,
            0,
            path.len() as i32,
        )],
    );
    path_field.omit_norms = true;
    path_field.stored = Some(StoredValue::Text(path));
    let mut document = Document::new().with(path_field);
    if let Some(count) = fulltext_tokens(index) {
        let tokens = (0..count)
            .map(|at| {
                Token::new(
                    format!("w{}", (at + index as u32) % 5).into_bytes(),
                    1,
                    0,
                    1,
                )
            })
            .collect();
        document = document.with(Field::indexed(
            ":fulltext",
            IndexOptions::DocumentsAndFrequenciesAndPositions,
            tokens,
        ));
    }
    if index % 5 != 2 {
        document = document.with(doc_value(
            ":dvlong",
            DocValue::Numeric(i64::from(index) * 1000 - 7),
        ));
    }
    if index % 4 != 1 {
        document = document.with(doc_value(
            ":dvstr",
            DocValue::Sorted(format!("v{}", index % 37).into_bytes()),
        ));
    }
    document = document.with(doc_value(
        "facet",
        DocValue::SortedSet(
            (0..index % 3)
                .map(|k| format!("f{}", (index + k) % 7).into_bytes())
                .collect(),
        ),
    ));
    if index % 6 != 0 {
        document = document.with(doc_value(
            "bin",
            DocValue::Binary(vec![index as u8; (index % 5) as usize]),
        ));
    }
    document
}

/// One flushed segment of `documents` [`document`]s under `codec`.
fn written(codec: SegmentCodec, documents: i32) -> MemoryDirectory {
    let runs = std::env::temp_dir().join(format!(
        "froe-doc-values-reader-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&runs).expect("the run directory");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        RunLocation::new(&runs, "doc-values"),
        SortBudget::of_bytes(1 << 30),
    )
    .with_codec(codec);
    for index in 0..documents {
        writer.add_document(&document(index)).expect("add");
    }
    let (directory, _) = writer.finish().expect("finish");
    let _ = std::fs::remove_dir_all(&runs);
    MemoryDirectory { files: directory.0 }
}

/// Every document of froe's index reads back its values: the
/// `:fulltext` norm, the long with its missing bit, the string's
/// ordinal and value, the facets and the bytes.
fn assert_documents_read_back(
    leaf: &SegmentReader<'_>,
    norms: &NormsReader,
    reader: &DocValuesReader,
) {
    let infos = leaf.field_infos();
    let fulltext = norms
        .norms(infos, ":fulltext")
        .expect("norms")
        .expect("norms");
    let numeric = reader
        .numeric(infos, ":dvlong")
        .expect("numeric")
        .expect("a field");
    let sorted = reader
        .sorted(infos, ":dvstr")
        .expect("sorted")
        .expect("a field");
    let mut facets = reader
        .sorted_set(infos, "facet")
        .expect("set")
        .expect("a field");
    let binary = reader
        .binary(infos, "bin")
        .expect("binary")
        .expect("a field");
    let mut with_long = reader
        .docs_with_field(infos, ":dvlong")
        .expect("bits")
        .expect("bits");
    for index in 0..leaf.max_doc() {
        let expected_norm = fulltext_tokens(index).map_or(0, |count| norm_byte(1.0, count));
        assert_eq!(
            fulltext.get(index).expect("a norm"),
            i64::from(expected_norm as i8)
        );
        let long = (index % 5 != 2).then_some(i64::from(index) * 1000 - 7);
        assert_eq!(numeric.get(index).expect("a value"), long.unwrap_or(0));
        assert_eq!(with_long.get(index).expect("a bit"), long.is_some());
        let ord = sorted.ord(index).expect("an ordinal");
        let value = (ord >= 0).then(|| sorted.lookup_ord(ord).expect("a value"));
        let expected = (index % 4 != 1).then(|| format!("v{}", index % 37).into_bytes());
        assert_eq!(value, expected, "document {index}");
        let expected: BTreeSet<Vec<u8>> = (0..index % 3)
            .map(|k| format!("f{}", (index + k) % 7).into_bytes())
            .collect();
        let read: BTreeSet<Vec<u8>> = ords_of(facets.as_mut(), index, 10)
            .into_iter()
            .map(|ord| facets.lookup_ord(ord).expect("a facet"))
            .collect();
        assert_eq!(read, expected, "document {index}");
        let bytes = vec![
            index as u8;
            if index % 6 == 0 {
                0
            } else {
                (index % 5) as usize
            }
        ];
        assert_eq!(binary.get(index).expect("bytes"), bytes);
    }
    assert_eq!(sorted.value_count(), 37);
    assert_eq!(sorted.lookup_term(b"v10").expect("a lookup"), 2);
    assert_eq!(sorted.lookup_term(b"v").expect("a lookup"), -1);
}

/// What a search reads of froe's own index, under the three codecs Oak
/// selects: norms where the field keeps them, each doc-values type by
/// name with `None` for the wrong type, an absent field or a field
/// without doc values — through `.dvd` flat or `_Lucene45_0.dvd`.
#[test]
fn froe_s_own_index_reads_back_under_each_codec() {
    for codec in [
        SegmentCodec::Oak,
        SegmentCodec::Lucene46,
        SegmentCodec::Compressing,
    ] {
        let directory = written(codec, 700);
        let composite = CompositeSegments::open(&directory)
            .expect("the commit opens")
            .expect("a commit");
        let leaf = &composite.leaves()[0];
        let infos = leaf.field_infos();
        let norms = NormsReader::open(leaf)
            .expect("norms")
            .expect("a norms field");
        assert!(norms.norms(infos, ":path").expect("no norms").is_none());
        assert!(norms.norms(infos, "absent").expect("no field").is_none());
        let reader = DocValuesReader::open(leaf).expect("doc values");
        assert_eq!(
            reader.producers[0].data_name.contains("_Lucene45_0.dvd"),
            codec == SegmentCodec::Lucene46,
            "{codec:?}"
        );
        assert!(
            reader
                .sorted(infos, ":dvlong")
                .expect("wrong type")
                .is_none()
        );
        assert!(
            reader
                .numeric(infos, ":dvstr")
                .expect("wrong type")
                .is_none()
        );
        assert!(
            reader
                .numeric(infos, ":path")
                .expect("no doc values")
                .is_none()
        );
        assert!(reader.numeric(infos, "absent").expect("no field").is_none());
        assert!(
            reader
                .docs_with_field(infos, ":path")
                .expect("none")
                .is_none()
        );
        assert_eq!(
            DocValuesReader::doc_values_type(infos, ":dvstr"),
            Some(DocValuesType::Sorted)
        );
        assert_documents_read_back(leaf, &norms, &reader);
    }
}

// ---------------------------------------------------------------------------
// Corrupt input.

/// Reads a sorted field's ordinals, values and lookups, whatever they
/// answer.
fn exercise_sorted(values: &dyn SortedValues, docs: &[i32]) {
    for doc in docs {
        let Ok(ord) = values.ord(*doc) else {
            continue;
        };
        if let Ok(bytes) = values.lookup_ord(ord) {
            let _ = values.lookup_term(&bytes);
        }
    }
    let _ = values.lookup_term(b"v1");
}

/// Reads a sorted set's ordinals and values, at most sixteen a document.
fn exercise_sorted_set(values: &mut dyn SortedSetValues, docs: &[i32]) {
    for doc in docs {
        if values.set_document(*doc).is_err() {
            continue;
        }
        for _ in 0..16 {
            match values.next_ord() {
                Ok(ord) if ord != NO_MORE_ORDS => {
                    let _ = values.lookup_ord(ord);
                }
                _ => break,
            }
        }
    }
}

/// Reads every doc-values getter of `field`, whatever it answers.
fn exercise_field(reader: &DocValuesReader, infos: &FieldInfos, name: &str, docs: &[i32]) {
    if let Ok(Some(values)) = reader.numeric(infos, name) {
        for doc in docs {
            let _ = values.get(*doc);
        }
    }
    if let Ok(Some(values)) = reader.binary(infos, name) {
        for doc in docs {
            let _ = values.get(*doc);
        }
    }
    if let Ok(Some(values)) = reader.sorted(infos, name) {
        exercise_sorted(values.as_ref(), docs);
    }
    if let Ok(Some(mut values)) = reader.sorted_set(infos, name) {
        exercise_sorted_set(values.as_mut(), docs);
    }
    if let Ok(Some(mut with)) = reader.docs_with_field(infos, name) {
        for doc in docs {
            let _ = with.get(*doc);
        }
    }
}

/// Reads everything a search reads of norms and doc values, whatever it
/// answers.
fn exercise(directory: &MemoryDirectory) {
    let Ok(Some(composite)) = CompositeSegments::open(directory) else {
        return;
    };
    for leaf in composite.leaves() {
        let infos = leaf.field_infos();
        let docs: Vec<i32> = (0..leaf.max_doc().min(48))
            .chain([leaf.max_doc(), -1])
            .collect();
        if let Ok(Some(norms)) = NormsReader::open(leaf) {
            for field in infos.iter() {
                let Ok(Some(values)) = norms.norms(infos, &field.info.name) else {
                    continue;
                };
                for doc in &docs {
                    let _ = values.get(*doc);
                }
            }
        }
        let Ok(reader) = DocValuesReader::open(leaf) else {
            continue;
        };
        for field in infos.iter() {
            exercise_field(&reader, infos, &field.info.name, &docs);
        }
    }
}

/// Bytes of every file of froe's index under each codec and of a Lucene
/// index flipped, and files cut short: each read is an answer or an
/// error, never a panic, a runaway allocation or a loop.
#[test]
fn corrupt_input_is_an_error_not_a_panic() {
    let mut directories = vec![fixture("lucene-incremental/dvtype/3")];
    for codec in [
        SegmentCodec::Oak,
        SegmentCodec::Lucene46,
        SegmentCodec::Compressing,
    ] {
        directories.push(written(codec, 60));
    }
    for directory in &directories {
        exercise(directory);
        for (name, bytes) in &directory.files {
            let stride = (bytes.len() / 300).max(1);
            for at in (0..bytes.len()).step_by(stride) {
                for mutation in [0xffu8, 0x01, 0x80] {
                    let mut corrupted = MemoryDirectory {
                        files: directory.files.clone(),
                    };
                    corrupted.files.get_mut(name).expect("the file")[at] ^= mutation;
                    exercise(&corrupted);
                }
                if at % (stride * 7) == 0 {
                    let mut truncated = MemoryDirectory {
                        files: directory.files.clone(),
                    };
                    truncated
                        .files
                        .get_mut(name)
                        .expect("the file")
                        .truncate(at);
                    exercise(&truncated);
                }
            }
        }
    }

    // And the specific refusals.
    let header = |codec: &str| {
        let mut output = CodecOutput::new(Vec::new());
        output.write_header(codec, 1).expect("header");
        output.into_inner()
    };
    let mut meta = header("Lucene45ValuesMetadata");
    meta.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0x0f]);
    let old_data = {
        let mut output = CodecOutput::new(Vec::new());
        output
            .write_header("Lucene45DocValuesData", 0)
            .expect("header");
        output.into_inner()
    };
    assert!(matches!(
        Lucene45Producer::read("m", &meta, "d".to_owned(), old_data, 1),
        Err(SearchError::Corrupt(message)) if message.contains("Format versions mismatch")
    ));
    let mut negative = header("Lucene45ValuesMetadata");
    negative.extend_from_slice(&[0xfe, 0xff, 0xff, 0xff, 0x0f]);
    assert!(matches!(
        Lucene45Producer::read("m", &negative, "d".to_owned(), header("Lucene45DocValuesData"), 1),
        Err(SearchError::Corrupt(message)) if message.contains("Invalid field number")
    ));
    let mut unknown = header("Lucene41NormsMetadata");
    unknown.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4]);
    assert!(matches!(
        NormsReader::read("m", &unknown, "d".to_owned(), header("Lucene41NormsData"), 1),
        Err(SearchError::Corrupt(message)) if message.contains("Unknown format")
    ));
}
