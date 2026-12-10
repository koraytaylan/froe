//! The Lucene index writer, end to end.
//!
//! Documents in, an index out, read back with plan 0008's own readers. The
//! field infos are task 0911's oracle — its judge enumerates every field
//! with its options, and no task in this plan builds a `.fnm` reader — so
//! what is checked here is the file set, the document count, the commit,
//! and that spilling changes nothing about the bytes.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use froe::index::lucene::analysis::custom::AnalysisError;
use froe::index::lucene::codec::postings::IndexOptions;
use froe::index::lucene::codec::segment_info::SegmentDirectory;
use froe::index::lucene::compound::read_table_of_contents;
use froe::index::lucene::read::Reader;
use froe::index::lucene::segments::{read_commit_file, read_segment_info};
use froe::index::lucene::writer::{Inversion, ReadOnlyCodec};
use froe::progress::WorkUnit;
use froe::{
    DocValue, Document, LuceneField as Field, LuceneIndexWriter, Result, SegmentCodec, SortBudget,
    StoredValue, Token,
};

/// A directory that keeps what was written to it.
#[derive(Default)]
struct Collected {
    files: BTreeMap<String, Vec<u8>>,
}

impl SegmentDirectory for Collected {
    fn write_file(
        &mut self,
        name: &str,
        write: &mut dyn FnMut(&mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let mut bytes = Vec::new();
        write(&mut bytes)?;
        self.files.insert(name.to_owned(), bytes);
        Ok(())
    }
}

impl Collected {
    fn reader(&self, name: &str) -> Reader<Cursor<Vec<u8>>> {
        let bytes = self.files.get(name).expect("the file was written").clone();
        let length = bytes.len() as u64;
        Reader::new(Cursor::new(bytes), name, length)
    }
}

/// A working directory for the spills, removed with the test.
struct Workspace {
    path: std::path::PathBuf,
}

impl Workspace {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "froe-lucene-writer-tests-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create the workspace");
        Self { path }
    }

    fn runs(&self, prefix: &str) -> froe::RunLocation {
        froe::RunLocation::new(&self.path, prefix)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn token(text: &str, increment: i32, start: i32) -> Token {
    Token::new(
        text.as_bytes().to_vec(),
        increment,
        start,
        start + text.len() as i32,
    )
}

fn tokens(words: &[&str]) -> Vec<Token> {
    let mut at = 0i32;
    words
        .iter()
        .map(|word| {
            let built = token(word, 1, at);
            at += word.len() as i32 + 1;
            built
        })
        .collect()
}

/// A document with every capability the writer has: an untokenized string
/// with a sorted doc value, a fulltext field with positions, offsets and
/// norms, a stored value, a numeric doc value, and two fields of one name.
fn capable_document(index: usize) -> Document {
    let path = format!("/content/node-{index}");
    let mut key = Field::indexed(":path", IndexOptions::Documents, vec![token(&path, 1, 0)]);
    key.omit_norms = true;
    key.doc_value = Some(DocValue::Sorted(path.as_bytes().to_vec()));
    key.stored = Some(StoredValue::Text(path.clone()));

    let fulltext = Field::indexed(
        ":fulltext",
        IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets,
        tokens(&["alpha", "beta", "alpha"]),
    );

    // Two fields of one name, which is what Oak writes for every
    // multi-valued property.
    let first = Field::indexed(
        "tags",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        tokens(&["red", "blue"]),
    );
    let mut second = Field::indexed(
        "tags",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        tokens(&["green"]),
    );
    second.omit_norms = false;

    let mut ordering = Field::stored(":depth", StoredValue::Integer(index as i32 + 1));
    ordering.doc_value = Some(DocValue::Numeric(index as i64 * 7 - 3));

    let mut facets = Field::indexed("facets", IndexOptions::Documents, Vec::new());
    facets.indexed = false;
    facets.doc_value = Some(DocValue::SortedSet(vec![
        b"one".to_vec(),
        format!("many-{}", index % 3).into_bytes(),
    ]));

    Document::new()
        .with(key)
        .with(fulltext)
        .with(first)
        .with(second)
        .with(ordering)
        .with(facets)
}

fn write(name: &str, documents: usize, budget_bytes: usize) -> (Collected, froe::WrittenIndex) {
    let workspace = Workspace::new(name);
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(budget_bytes),
    );
    for index in 0..documents {
        writer
            .add_document(&capable_document(index))
            .expect("add the document");
    }
    writer.finish().expect("finish")
}

/// A budget large enough that nothing spills.
const ROOMY: usize = 16 * 1024 * 1024;

#[test]
fn a_corpus_of_every_capability_becomes_a_readable_index() {
    let (directory, written) = write("capable", 12, ROOMY);

    assert_eq!(
        written.files,
        vec!["_0.cfe", "_0.cfs", "_0.si", "segments.gen", "segments_1"]
    );
    assert_eq!(written.document_count, 12);
    assert_eq!(written.statistics.skipped_over_long_terms, 0);

    let info = read_segment_info(&mut directory.reader("_0.si")).expect("read the .si");
    assert_eq!(info.document_count, 12);
    assert!(info.compound);
    assert_eq!(info.files, vec!["_0.cfs", "_0.cfe", "_0.si"]);

    let data_length = directory.files["_0.cfs"].len() as i64;
    let table = read_table_of_contents(&mut directory.reader("_0.cfe"), data_length)
        .expect("read the .cfe");
    let mut names: Vec<&str> = table
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            ".doc", ".dvd", ".dvm", ".fdt", ".fdx", ".fnm", ".nvd", ".nvm", ".pay", ".pos", ".tim",
            ".tip"
        ],
        "every format the corpus exercises is inside the compound file"
    );

    let commit = read_commit_file(&mut directory.reader("segments_1"), "segments_1", |name| {
        Ok(directory.reader(name))
    })
    .expect("read the commit");
    assert_eq!(commit.counter, 1);
    assert_eq!(commit.live_document_count(), 12);
    assert_eq!(commit.segments[0].codec_name, "oakCodec");
}

#[test]
fn a_corpus_that_spills_produces_the_same_bytes_as_one_that_does_not() {
    let (roomy, roomy_written) = write("roomy", 40, ROOMY);
    // One record at a time: every push spills, every merge runs.
    let (spilled, spilled_written) = write("spilled", 40, 1);

    assert_eq!(roomy_written, spilled_written);
    assert_eq!(
        roomy.files.keys().collect::<Vec<_>>(),
        spilled.files.keys().collect::<Vec<_>>()
    );
    for (name, bytes) in &roomy.files {
        assert_eq!(
            bytes, &spilled.files[name],
            "{name} came out the same whether or not the runs spilled"
        );
    }
}

#[test]
fn a_writer_that_received_no_document_commits_no_segment() {
    let workspace = Workspace::new("empty");
    let writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    );
    let (directory, written) = writer.finish().expect("finish");
    assert_eq!(written.files, vec!["segments.gen", "segments_1"]);
    assert_eq!(written.document_count, 0);
    assert_eq!(
        directory.files.keys().collect::<Vec<_>>(),
        vec!["segments.gen", "segments_1"],
        "no `_0` file was opened at all"
    );

    let commit = read_commit_file(&mut directory.reader("segments_1"), "segments_1", |name| {
        Ok(directory.reader(name))
    })
    .expect("read the commit");
    assert!(commit.segments.is_empty());
    assert_eq!(commit.counter, 0);
}

#[test]
fn an_over_long_term_is_skipped_and_its_document_kept() {
    let workspace = Workspace::new("over-long");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    );
    let long = "x".repeat(froe::MAXIMUM_TERM_LENGTH + 1);
    let mut field = Field::indexed(
        "body",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        vec![token("short", 1, 0), token(&long, 1, 6)],
    );
    field.omit_norms = false;
    writer
        .add_document(&Document::new().with(field))
        .expect("the document is kept");
    let (_, written) = writer.finish().expect("finish");
    assert_eq!(written.document_count, 1, "the document survived");
    assert_eq!(written.statistics.skipped_over_long_terms, 1);
}

/// The one `.fnm` byte this suite reads, because Lucene's own writer
/// cannot produce the value froe used to write here and the conformance
/// judge prints `hasNorms()` rather than the bit.
#[test]
fn a_field_that_is_not_indexed_carries_no_omit_norms_bit() {
    let workspace = Workspace::new("omit-norms-bit");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    );
    let mut stored = Field::stored("blob", StoredValue::Integer(7));
    stored.doc_value = Some(DocValue::Numeric(7));
    writer
        .add_document(&Document::new().with(stored))
        .expect("add the document");
    let (directory, _) = writer.finish().expect("finish");

    let compound = &directory.files["_0.cfs"];
    let data_length = compound.len() as i64;
    let table = read_table_of_contents(&mut directory.reader("_0.cfe"), data_length)
        .expect("read the .cfe");
    let entry = table
        .entries
        .iter()
        .find(|entry| entry.name == ".fnm")
        .expect("the segment carries field infos");
    let start = usize::try_from(entry.offset).expect("an offset inside the file");
    let end = start + usize::try_from(entry.length).expect("a length inside the file");
    let field_infos = &compound[start..end];
    // Header, then a `VInt` field count, then the one field's name as a
    // `VInt`-prefixed string, its number, and the bits byte.
    let name = b"\x04blob";
    let at = field_infos
        .windows(name.len())
        .position(|window| window == name)
        .expect("the field's name is in the record");
    let bits = field_infos[at + name.len() + 1];
    assert_eq!(
        bits, 0x00,
        "a field that is not indexed carries neither IS_INDEXED (0x01) nor \
         OMIT_NORMS (0x10): `FieldInfo`'s constructor stores false for a \
         non-indexed field, so Oak's own writer never sets the bit"
    );
}

#[test]
fn a_term_at_the_maximum_length_is_kept_and_one_byte_over_is_skipped() {
    // The skip test is `MAXIMUM_TERM_LENGTH + 1` above, which is
    // expressed in the constant it should be pinning: it passes whatever
    // the constant says. The value itself is only pinned by keeping the
    // term one byte below it, where `BytesRefHash.add`'s own test
    // (`length + 2 > BYTE_BLOCK_SIZE`, §7) still admits it.
    let workspace = Workspace::new("term-limit");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    );
    assert_eq!(
        froe::MAXIMUM_TERM_LENGTH,
        32_766,
        "BYTE_BLOCK_SIZE - 2, which is what the writer's own limit is"
    );
    let longest = "x".repeat(froe::MAXIMUM_TERM_LENGTH);
    let over = "y".repeat(froe::MAXIMUM_TERM_LENGTH + 1);
    let mut field = Field::indexed(
        "body",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        vec![token(&longest, 1, 0), token(&over, 1, 1)],
    );
    field.omit_norms = false;
    writer
        .add_document(&Document::new().with(field))
        .expect("the document is kept");
    let (_, written) = writer.finish().expect("finish");
    assert_eq!(written.document_count, 1);
    assert_eq!(
        written.statistics.skipped_over_long_terms, 1,
        "the term at the limit is kept and only the one past it is skipped"
    );
}

#[test]
fn a_boost_on_a_field_that_omits_norms_is_refused() {
    let workspace = Workspace::new("boost");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    );
    let mut field = Field::indexed(
        "body",
        IndexOptions::DocumentsAndFrequencies,
        vec![token("a", 1, 0)],
    );
    field.omit_norms = true;
    field.boost = 2.0;
    let refusal = writer
        .add_document(&Document::new().with(field))
        .expect_err("the boost would be discarded");
    assert!(refusal.to_string().contains("omits norms"), "{refusal}");
}

/// Lucene 4.7.2's inverter throws an `IllegalArgumentException` on a first
/// token at increment zero (`DocInverterPerField`), which leaves the
/// document numbered and deleted — the image's `IndexWriter` wrote
/// `first position increment must be > 0 (got 0) for field 'f'` and a
/// `.del` for it (`lucene_writer_gap_tests.rs` compares the bytes).
#[test]
fn a_first_token_at_position_increment_zero_leaves_a_deleted_document() {
    let workspace = Workspace::new("increment");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    );
    let field = Field::indexed(
        "body",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        vec![token("a", 0, 0)],
    );
    let inversion = writer
        .add_document(&Document::new().with(field))
        .expect("Lucene keeps the document, deleted");
    let Inversion::Deleted(failure) = inversion else {
        panic!("the inverter throws on the first token");
    };
    assert!(failure.is_illegal_argument());
    let AnalysisError::Java(exception) = &failure.error else {
        panic!("a Java exception");
    };
    assert_eq!(
        exception.message.as_deref(),
        Some("first position increment must be > 0 (got 0) for field 'body'")
    );
    assert_eq!(writer.dropped_documents(), 1);
}

/// A `StringField`: one untokenized, stored term, no norms.
fn string_field(name: &str, value: &str) -> Field {
    let mut field = Field::indexed(name, IndexOptions::Documents, vec![token(value, 1, 0)]);
    field.omit_norms = true;
    field.stored = Some(StoredValue::Text(value.to_owned()));
    field
}

fn doc_value_field(name: &str, value: DocValue) -> Field {
    let mut field = Field::indexed(name, IndexOptions::Documents, Vec::new());
    field.indexed = false;
    field.omit_norms = false;
    field.doc_value = Some(value);
    field
}

/// A compound file's sub-files by name.
fn sub_files(entries: &[u8], data: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut reader = Reader::new(
        Cursor::new(entries.to_vec()),
        "_0.cfe",
        entries.len() as u64,
    );
    let table = read_table_of_contents(&mut reader, data.len() as i64).expect("read the .cfe");
    table
        .entries
        .iter()
        .map(|entry| {
            let start = usize::try_from(entry.offset).expect("an offset");
            let end = start + usize::try_from(entry.length).expect("a length");
            (entry.name.clone(), data[start..end].to_vec())
        })
        .collect()
}

/// The segment Oak 1.90.0's `IndexWriter` (Lucene 4.7.2, `OakCodec`,
/// compound) wrote for three documents, the second of which gives `:dvx`
/// a second doc-value type: `_0.cfs`, `_0.cfe` and `_0_1.del`.
const DROPPED_FIXTURE: &str = "lucene-4-7-dropped-document";

/// A document whose field changes its doc-value type is dropped, not
/// refused: Lucene numbers it, keeps the field numbers and doc values of
/// the fields before the failing one, inverts nothing, and marks it
/// deleted.
#[test]
fn a_second_doc_value_type_for_one_field_drops_the_document_as_lucene_does() {
    let workspace = Workspace::new("doc-value-type");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    );
    let documents = [
        Document::new()
            .with(string_field(":path", "/a"))
            .with(doc_value_field(":dvx", DocValue::Numeric(5))),
        Document::new()
            .with(string_field(":path", "/b"))
            .with(string_field("early", "e"))
            .with(Field::indexed(
                "body",
                IndexOptions::DocumentsAndFrequenciesAndPositions,
                vec![token("some words", 1, 0)],
            ))
            .with(doc_value_field(":dvy", DocValue::Sorted(b"y".to_vec())))
            .with(doc_value_field(":dvx", DocValue::Sorted(b"x".to_vec())))
            .with(string_field("late", "l")),
        Document::new().with(string_field(":path", "/c")),
    ];
    for document in &documents {
        writer
            .add_document(document)
            .expect("a dropped document is no error");
    }
    assert_eq!(writer.dropped_documents(), 1);
    let (directory, written) = writer.finish().expect("finish");
    assert_eq!((written.document_count, written.deleted_count), (3, 1));
    assert_eq!(
        written.files,
        [
            "_0.cfe",
            "_0.cfs",
            "_0.si",
            "_0_1.del",
            "segments.gen",
            "segments_1"
        ]
    );

    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(DROPPED_FIXTURE);
    let read = |name: &str| std::fs::read(fixture.join(name)).expect("read the fixture");
    assert_eq!(directory.files["_0_1.del"], read("_0_1.del"));
    // Field infos — `body`, met only in the dropped document, indexed and
    // without norms — stored fields with the dropped document's empty
    // record, postings and terms are Lucene's bytes — `.doc`'s
    // packed-format table included, now that froe chooses `ForUtil`'s
    // formats as Lucene does. `.dvd` and `.dvm` differ only in the order of
    // their two fields, which Lucene takes from a hash map's iteration.
    let ours = sub_files(&directory.files["_0.cfe"], &directory.files["_0.cfs"]);
    let lucene = sub_files(&read("_0.cfe"), &read("_0.cfs"));
    for name in [".fnm", ".fdt", ".fdx", ".doc", ".pos", ".tim", ".tip"] {
        assert!(ours[name] == lucene[name], "{name} differs from Lucene's");
    }

    let commit = read_commit_file(&mut directory.reader("segments_1"), "segments_1", |name| {
        Ok(directory.reader(name))
    })
    .expect("read the commit");
    let segment = &commit.segments[0];
    assert_eq!(
        (segment.deletion_generation, segment.deletion_count),
        (1, 1)
    );
    assert_eq!(commit.live_document_count(), 2);
}

#[test]
fn the_index_document_work_unit_reads_in_both_numbers() {
    assert_eq!(WorkUnit::IndexDocuments.plural_noun(), "index documents");
    assert_eq!(WorkUnit::IndexDocuments.singular_noun(), "index document");
    assert_eq!(WorkUnit::IndexDocuments.noun_for(1), "index document");
    assert_eq!(WorkUnit::IndexDocuments.noun_for(0), "index documents");
    assert_eq!(WorkUnit::IndexDocuments.noun_for(12), "index documents");
}

#[test]
fn a_field_whose_options_downgrade_writes_none_of_the_positions_it_buffered() {
    // The first document indexes with positions and the second without, so
    // the segment-wide options end as the lesser — and the positions the
    // first buffered are never written, which is what Lucene's own flush
    // does when it reads the field's options at flush time.
    let workspace = Workspace::new("downgrade");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    );
    let mut first = Field::indexed(
        "body",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        tokens(&["alpha", "beta"]),
    );
    first.omit_norms = true;
    writer
        .add_document(&Document::new().with(first))
        .expect("the first document");

    let mut second = Field::indexed(
        "body",
        IndexOptions::DocumentsAndFrequencies,
        tokens(&["alpha"]),
    );
    second.omit_norms = true;
    writer
        .add_document(&Document::new().with(second))
        .expect("the second document");

    let (directory, written) = writer.finish().expect("finish");
    assert_eq!(written.document_count, 2);
    let data_length = directory.files["_0.cfs"].len() as i64;
    let table = read_table_of_contents(&mut directory.reader("_0.cfe"), data_length)
        .expect("read the .cfe");
    let names: Vec<&str> = table
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert!(
        !names.contains(&".pos"),
        "no field ends with positions, so there is no .pos at all: {names:?}"
    );
}

/// `Lucene46Probe`'s words: a fixed cycle, with two-byte, three-byte and
/// astral UTF-8 among them.
const PROBE_WORDS: [&str; 15] = [
    "alpha",
    "beta",
    "gamma",
    "delta",
    "epsilon",
    "zeta",
    "eta",
    "theta",
    "iota",
    "kappa",
    "lambda",
    "mu",
    "\u{e9}t\u{e9}",
    "\u{4e2d}\u{6587}",
    "\u{1f600}",
];

fn probe_words(seed: usize, count: usize) -> String {
    (0..count)
        .map(|at| PROBE_WORDS[(seed * 7 + at * 13 + (at * at) % 5) % PROBE_WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// The probe's document `at`, field for field in its order.
fn probe_document(at: usize) -> Document {
    let mut document = Document::new().with(string_field(":path", &format!("/content/node/{at}")));
    let title = probe_words(at, 1 + at % 4);
    let mut title_field = Field::indexed(
        "title",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        vec![token(&title, 1, 0)],
    );
    title_field.omit_norms = false;
    document = document.with(title_field);
    if at % 3 != 1 {
        let excerpt = probe_words(at * 3, at % 37);
        document = document.with(Field::stored("excerpt", StoredValue::Text(excerpt)));
    }
    if at % 50 == 7 {
        let bytes = (0..=at % 23)
            .map(|offset| (offset * 31 + at) as u8)
            .collect();
        document = document.with(Field::stored("blob", StoredValue::Binary(bytes)));
    }
    if at == 150 {
        document = document.with(Field::stored(
            "huge",
            StoredValue::Text(probe_words(5, 6000)),
        ));
    }
    let square = i64::try_from(at * at).expect("small") - 5000;
    document = document.with(doc_value_field(":dvn", DocValue::Numeric(square)));
    // `zboth` — indexed and sorted doc values both, so all four
    // attributes — sorts last by name as by number: froe writes postings in
    // number order where Lucene goes by name (§10.3 of the codec analysis).
    if at.is_multiple_of(4) {
        let value = format!("v{}", at % 9);
        let mut both = string_field("zboth", &value);
        both.stored = None;
        document = document.with(both).with(doc_value_field(
            "zboth",
            DocValue::Sorted(value.into_bytes()),
        ));
    }
    document
}

/// The segment Lucene 4.7.2's own `IndexWriter` wrote with `Lucene46Codec`
/// for `probe_document(0..300)`.
const LUCENE46_FIXTURE: &str = "lucene-4-7-lucene46-codec";

/// `Lucene46` stores fields in LZ4 chunks — of 128 documents, or 16 KiB,
/// one of them sliced past 32 KiB — and names its postings and doc values
/// per format, with the format and suffix as attributes: `.fdt`, `.fdx`,
/// `.fnm`, `.pos`, `.tim` and `.tip` are Lucene's bytes, and the compound
/// file holds the same names.
#[test]
fn the_lucene46_codec_writes_lucene_s_compressed_stored_fields_and_per_field_files() {
    let workspace = Workspace::new("lucene46");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    )
    .with_codec(SegmentCodec::Lucene46);
    for at in 0..300 {
        writer.add_document(&probe_document(at)).expect("add");
    }
    let (directory, _) = writer.finish().expect("finish");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(LUCENE46_FIXTURE);
    let read = |name: &str| std::fs::read(fixture.join(name)).expect("read the fixture");
    let ours = sub_files(&directory.files["_0.cfe"], &directory.files["_0.cfs"]);
    let lucene = sub_files(&read("_0.cfe"), &read("_0.cfs"));
    assert_eq!(
        ours.keys().collect::<Vec<_>>(),
        lucene.keys().collect::<Vec<_>>()
    );
    for name in [
        ".fnm",
        ".fdt",
        ".fdx",
        "_Lucene41_0.pos",
        "_Lucene41_0.tim",
        "_Lucene41_0.tip",
    ] {
        assert!(ours[name] == lucene[name], "{name} differs from Lucene's");
    }
    let commit = read_commit_file(&mut directory.reader("segments_1"), "segments_1", |name| {
        Ok(directory.reader(name))
    })
    .expect("read the commit");
    assert_eq!(commit.segments[0].codec_name, "Lucene46");
}

/// `CompressingProbe`'s document `at`: `probe_document`'s fields, with a
/// longer excerpt so the 1 KiB chunks pass an `.fdx` block of 1024, a run
/// of 300 documents storing nothing (chunks closed at 128 documents, of no
/// bytes), a 30 KiB document (sliced) and a 1.4 KiB one (not).
fn compressing_probe_document(at: usize) -> Document {
    let stores = !(1000..1300).contains(&at);
    let mut document = Document::new();
    if stores {
        document = document.with(string_field(":path", &format!("/content/node/{at}")));
    }
    let mut title_field = Field::indexed(
        "title",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        vec![token(&probe_words(at, 1 + at % 4), 1, 0)],
    );
    title_field.omit_norms = false;
    document = document.with(title_field);
    if stores {
        if at % 3 != 1 {
            let excerpt = probe_words(at * 3, at % 61);
            document = document.with(Field::stored("excerpt", StoredValue::Text(excerpt)));
        }
        if at % 50 == 7 {
            let bytes = (0..=at % 23)
                .map(|offset| (offset * 31 + at) as u8)
                .collect();
            document = document.with(Field::stored("blob", StoredValue::Binary(bytes)));
        }
        let huge = match at {
            150 => Some(probe_words(5, 6000)),
            400 => Some(probe_words(11, 250)),
            _ => None,
        };
        if let Some(huge) = huge {
            document = document.with(Field::stored("huge", StoredValue::Text(huge)));
        }
    }
    let square = i64::try_from(at * at).expect("small") - 5000;
    document = document.with(doc_value_field(":dvn", DocValue::Numeric(square)));
    if at.is_multiple_of(4) {
        let value = format!("v{}", at % 9);
        let mut both = string_field("zboth", &value);
        both.stored = None;
        document = document.with(both).with(doc_value_field(
            "zboth",
            DocValue::Sorted(value.into_bytes()),
        ));
    }
    document
}

/// The segment Lucene 4.7.2's own `IndexWriter` wrote with Oak's
/// `compressingCodec` for `compressing_probe_document(0..12000)`.
const COMPRESSING_FIXTURE: &str = "lucene-4-7-compressing-codec";

/// `compressingCodec` stores fields in Deflate chunks of 1 KiB through one
/// compressor, and keeps `oakCodec`'s flat postings and doc values: the
/// compound file holds Lucene's names, every sub-file the codec decides is
/// Lucene's bytes, and the commit names the codec.
#[test]
fn the_compressing_codec_writes_lucene_s_deflate_chunks() {
    let workspace = Workspace::new("compressing");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        workspace.runs("writer"),
        SortBudget::of_bytes(ROOMY),
    )
    .with_codec(SegmentCodec::Compressing);
    for at in 0..12_000 {
        writer
            .add_document(&compressing_probe_document(at))
            .expect("add");
    }
    let (directory, _) = writer.finish().expect("finish");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(COMPRESSING_FIXTURE);
    let read = |name: &str| std::fs::read(fixture.join(name)).expect("read the fixture");
    let ours = sub_files(&directory.files["_0.cfe"], &directory.files["_0.cfs"]);
    let lucene = sub_files(&read("_0.cfe"), &read("_0.cfs"));
    assert_eq!(
        ours.keys().collect::<Vec<_>>(),
        lucene.keys().collect::<Vec<_>>()
    );
    // `.doc` and `.tip` are §10.3's valid alternatives — `PACKED` at every
    // bit width, linear transducer arcs — which no codec changes.
    let differing: Vec<&String> = ours
        .iter()
        .filter(|(name, bytes)| {
            ![".doc", ".tip"].contains(&name.as_str()) && lucene[*name] != **bytes
        })
        .map(|(name, _)| name)
        .collect();
    assert!(differing.is_empty(), "{differing:?} differ from Lucene's");
    let commit = read_commit_file(&mut directory.reader("segments_1"), "segments_1", |name| {
        Ok(directory.reader(name))
    })
    .expect("read the commit");
    assert_eq!(commit.segments[0].codec_name, "compressingCodec");
}

/// The four codecs Lucene 4.7.2 keeps for reading fail where its own
/// `IndexWriter` fails with them, in the image's JVM: `Lucene41` at the
/// first document, the others when a segment holding one is flushed; and a
/// writer that received no document commits under any of them.
#[test]
fn a_read_only_codec_fails_where_lucene_s_writer_does() {
    for codec in [
        ReadOnlyCodec::Lucene40,
        ReadOnlyCodec::Lucene41,
        ReadOnlyCodec::Lucene42,
        ReadOnlyCodec::Lucene45,
    ] {
        let workspace = Workspace::new("read-only");
        let writer = || {
            LuceneIndexWriter::new(
                Collected::default(),
                workspace.runs("writer"),
                SortBudget::of_bytes(ROOMY),
            )
            .with_codec(SegmentCodec::ReadOnly(codec))
        };
        writer().finish().expect("an empty index commits");
        let mut written = writer();
        let added = written.add_document(&probe_document(0));
        let failure = if codec == ReadOnlyCodec::Lucene41 {
            added.expect_err("Lucene41 throws at the first document")
        } else {
            added.expect("the document is buffered");
            let Err(failure) = written.finish() else {
                panic!("{codec:?}: the flush throws");
            };
            failure
        };
        assert!(
            matches!(&failure, froe::Error::LuceneCodecCannotWrite { codec: name } if name == SegmentCodec::ReadOnly(codec).name()),
            "{codec:?}: {failure}"
        );
    }
}
