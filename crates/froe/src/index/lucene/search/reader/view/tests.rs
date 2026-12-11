//! The leaf view and the composite's statistics against the documents
//! their fixtures were written from: froe-written sessions with later
//! deletions (statistics, norms, doc values and stored documents per
//! leaf), Lucene's own merged commit with a deletion (statistics derived
//! from its script), the same commit read through `OakDirectory` from a
//! store, `FindSegmentsFile`'s generation choice and fallbacks,
//! `getIndexedFields`' merge and order, and corrupt bytes.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    CollectionStatistics, IndexReaderView, MergedField, TermStatistics, merge_field_infos,
    open_index_directory,
};
use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::definition::IndexDefinition;
use crate::index::lucene::codec::field_infos::{DocValuesType, FieldInfo};
use crate::index::lucene::codec::norms::norm_byte;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::incremental::{
    MergePolicyChoice, SessionPlaces, WriterCall, WriterSettings, run_session,
};
use crate::index::lucene::search::api::{LeafReaderView, PostingsFlags, SearchError};
use crate::index::lucene::search::reader::segment::commit::commit_file_name;
use crate::index::lucene::search::reader::segment::tests::{fixture, stored_text};
use crate::index::lucene::search::reader::segment::{MemoryDirectory, SearchDirectory};
use crate::index::lucene::writer::{DocValue, Document, Field, SegmentCodec, StoredValue, Token};
use crate::java_hash::spread_hash;
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
};

// ---------------------------------------------------------------------------
// Helpers.

/// A scratch directory of this test's own.
fn scratch(purpose: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "froe-view-{purpose}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&path).expect("the scratch directory");
    path
}

/// Opens the reader over `directory`, which must hold a commit.
fn open(directory: &dyn SearchDirectory) -> IndexReaderView<'_> {
    IndexReaderView::open(directory)
        .expect("the reader opens")
        .expect("a commit")
}

/// The order a `java.util.HashSet<String>` of a few `names` iterates in:
/// by slot of the default sixteen, each name alone in its slot.
fn hash_set_order(names: &[&str]) -> Vec<String> {
    let mut slotted: Vec<(i32, &str)> = names
        .iter()
        .map(|name| (spread_hash(name) & 15, *name))
        .collect();
    slotted.sort_unstable();
    let slots: BTreeSet<i32> = slotted.iter().map(|(slot, _)| *slot).collect();
    assert_eq!(slots.len(), names.len(), "names that share a slot");
    slotted
        .into_iter()
        .map(|(_, name)| name.to_owned())
        .collect()
}

// ---------------------------------------------------------------------------
// froe-written sessions.

/// The `body` tokens of document `n`: `common`, `w<n>`, and `twice` twice
/// in every fourth document.
fn body_words(n: usize) -> Vec<String> {
    let mut words = vec!["common".to_owned(), format!("w{n}")];
    if n.is_multiple_of(4) {
        words.extend(["twice".to_owned(), "twice".to_owned()]);
    }
    words
}

/// Tokens one space apart, each with increment 1.
fn tokens(words: &[String]) -> Vec<Token> {
    let mut at = 0i32;
    words
        .iter()
        .map(|word| {
            let length = i32::try_from(word.len()).expect("a short word");
            let token = Token::new(word.as_bytes().to_vec(), 1, at, at + length);
            at += length + 1;
            token
        })
        .collect()
}

/// A field carrying only a doc value.
fn doc_value(name: &str, value: DocValue) -> Field {
    let mut field = Field::stored(name, StoredValue::Integer(0));
    field.stored = None;
    field.doc_value = Some(value);
    field
}

/// `:dvlong` of document `n`, absent in every third.
fn long_value(n: usize) -> Option<i64> {
    (!n.is_multiple_of(3)).then(|| i64::try_from(n).expect("small") * 10 - 5)
}

/// Document `n`: `:path` (`DOCS_ONLY`, stored, no norms), `body` (with
/// positions and norms), `:dvlong` and `:dvstr`; in the first session a
/// stored-only `keep`, in the second an indexed `late`.
fn session_document(n: usize) -> Document {
    let path = format!("/content/n{n}");
    let mut path_field = Field::indexed(
        ":path",
        IndexOptions::Documents,
        tokens(std::slice::from_ref(&path)),
    );
    path_field.omit_norms = true;
    path_field.stored = Some(StoredValue::Text(path));
    let mut document = Document::new().with(path_field).with(Field::indexed(
        "body",
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        tokens(&body_words(n)),
    ));
    if let Some(value) = long_value(n) {
        document = document.with(doc_value(":dvlong", DocValue::Numeric(value)));
    }
    document = document.with(doc_value(
        ":dvstr",
        DocValue::Sorted(format!("s{}", n % 7).into_bytes()),
    ));
    if n < FIRST_SESSION {
        document = document.with(Field::stored("keep", StoredValue::Text(format!("k{n}"))));
    } else {
        document = document.with(Field::indexed(
            "late",
            IndexOptions::DocumentsAndFrequencies,
            tokens(&["l".to_owned()]),
        ));
    }
    document
}

/// The documents of the first session; the second adds the rest.
const FIRST_SESSION: usize = 60;
/// Every document written.
const DOCUMENTS: usize = 100;
/// The documents the third session deletes by `:path`.
const DELETED: [usize; 5] = [3, 30, 59, 60, 99];

/// Writes `sessions` through froe's session replay with no merges.
fn sessions(sessions: &[Vec<WriterCall>]) -> MemoryDirectory {
    let root = scratch("sessions");
    let mut directory = MemoryDirectory::default();
    for (at, calls) in sessions.iter().enumerate() {
        let session = root.join(at.to_string());
        let runs = RunLocation::new(&session, "runs");
        let budget = SortBudget::of_bytes(1 << 24);
        let listing: Vec<String> = directory.files.keys().cloned().collect();
        let settings = WriterSettings {
            codec: SegmentCodec::Oak,
            merge_policy: MergePolicyChoice::No,
            timestamps: vec![0],
            near_real_time: false,
        };
        let outcome = run_session(
            SessionPlaces {
                files: &directory,
                listing: &listing,
                scratch: &session,
                runs: &runs,
                budget: &budget,
            },
            calls,
            &settings,
        )
        .expect("the session");
        for name in &outcome.removed {
            directory.files.remove(name);
        }
        for (name, path) in &outcome.written {
            let bytes = std::fs::read(path).expect("a written file");
            directory.files.insert(name.clone(), bytes);
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    directory
}

/// Two sessions adding documents, each flushing a segment, and a third
/// deleting documents of both.
fn written_sessions() -> MemoryDirectory {
    let add = |range: std::ops::Range<usize>| -> Vec<WriterCall> {
        range
            .map(|n| WriterCall::Add {
                path: format!("/content/n{n}"),
                document: session_document(n),
            })
            .collect()
    };
    let deletes = DELETED
        .iter()
        .map(|n| WriterCall::DeleteTerm {
            path: format!("/content/n{n}"),
        })
        .collect();
    sessions(&[
        add(0..FIRST_SESSION),
        add(FIRST_SESSION..DOCUMENTS),
        deletes,
    ])
}

/// Per field, per term: the documents holding it and its occurrences.
type Inverted = BTreeMap<String, BTreeMap<Vec<u8>, (i64, i64)>>;

/// The statistics the written documents imply, deleted ones included:
/// every term's `(docFreq, totalTermFreq)` and every field's collection
/// statistics.
fn invert_written() -> (Inverted, BTreeMap<String, CollectionStatistics>) {
    let mut inverted = Inverted::new();
    let mut collections = BTreeMap::new();
    for n in 0..DOCUMENTS {
        for field in session_document(n).fields {
            if !field.indexed {
                continue;
            }
            let mut counts: BTreeMap<Vec<u8>, i64> = BTreeMap::new();
            for token in &field.tokens {
                *counts.entry(token.bytes.clone()).or_default() += 1;
            }
            let terms = inverted.entry(field.name.clone()).or_default();
            for (term, count) in &counts {
                let entry = terms.entry(term.clone()).or_default();
                entry.0 += 1;
                entry.1 += count;
            }
            let documents_only = field.options == IndexOptions::Documents;
            let collection =
                collections
                    .entry(field.name.clone())
                    .or_insert(CollectionStatistics {
                        max_doc: DOCUMENTS as i64,
                        doc_count: 0,
                        sum_total_term_freq: 0,
                        sum_doc_freq: 0,
                    });
            collection.doc_count += 1;
            collection.sum_doc_freq += counts.len() as i64;
            collection.sum_total_term_freq = if documents_only {
                -1
            } else {
                collection.sum_total_term_freq + field.tokens.len() as i64
            };
        }
    }
    for (field, terms) in &mut inverted {
        if field == ":path" {
            for entry in terms.values_mut() {
                entry.1 = -1;
            }
        }
    }
    (inverted, collections)
}

/// froe's sessions read as their documents: two leaves in session order
/// with their `docBase`, deleted documents counted in `maxDoc` and every
/// statistic but skipped by `numDocs`; each term's summed `docFreq` and
/// `totalTermFreq` and each field's collection statistics equal to the
/// documents written.
#[test]
fn froe_written_sessions_sum_their_statistics_over_the_leaves() {
    let directory = written_sessions();
    let reader = open(&directory);
    assert_eq!(reader.leaf_count(), 2);
    assert_eq!(reader.max_doc(), DOCUMENTS as i32);
    assert_eq!(reader.num_docs(), (DOCUMENTS - DELETED.len()) as i32);
    let bases: Vec<(usize, i32, i32)> = reader
        .leaves()
        .map(|leaf| (leaf.ord(), leaf.doc_base(), leaf.max_doc()))
        .collect();
    assert_eq!(bases, [(0, 0, 60), (1, 60, 40)]);

    let (inverted, collections) = invert_written();
    for (field, terms) in &inverted {
        for (term, (doc_freq, total_term_freq)) in terms {
            let expected = TermStatistics {
                doc_freq: *doc_freq,
                total_term_freq: *total_term_freq,
            };
            assert_eq!(
                reader.term_statistics(field, term).expect("statistics"),
                expected,
                "{field}:{}",
                String::from_utf8_lossy(term)
            );
            assert_eq!(
                i64::from(reader.doc_freq(field, term).expect("docFreq")),
                *doc_freq
            );
        }
        assert_eq!(
            reader.collection_statistics(field),
            collections[field],
            "{field}"
        );
    }
}

/// Spot checks of the inversion `invert_written` makes, and the
/// statistics of terms and fields some or every leaf lacks.
#[test]
fn froe_written_sessions_answer_absent_terms_and_fields() {
    let directory = written_sessions();
    let reader = open(&directory);
    assert_eq!(
        reader
            .term_statistics("body", b"common")
            .expect("statistics"),
        TermStatistics {
            doc_freq: 100,
            total_term_freq: 100
        }
    );
    assert_eq!(
        reader
            .term_statistics("body", b"twice")
            .expect("statistics"),
        TermStatistics {
            doc_freq: 25,
            total_term_freq: 50
        }
    );
    assert_eq!(
        reader
            .term_statistics(":path", b"/content/n3")
            .expect("statistics"),
        TermStatistics {
            doc_freq: 1,
            total_term_freq: -1
        }
    );
    assert_eq!(
        reader.term_statistics("late", b"l").expect("statistics"),
        TermStatistics {
            doc_freq: 40,
            total_term_freq: 40
        }
    );
    for (field, term) in [("body", &b"absent"[..]), ("absent", b"x"), ("keep", b"k1")] {
        assert_eq!(
            reader.term_statistics(field, term).expect("statistics"),
            TermStatistics {
                doc_freq: 0,
                total_term_freq: 0
            }
        );
    }
    for field in ["keep", ":dvlong", "absent"] {
        assert_eq!(
            reader.collection_statistics(field),
            CollectionStatistics {
                max_doc: 100,
                doc_count: 0,
                sum_total_term_freq: 0,
                sum_doc_freq: 0
            },
            "{field}"
        );
    }
    // `late` is only in the second leaf: its statistics are that leaf's.
    assert_eq!(
        reader.collection_statistics("late"),
        CollectionStatistics {
            max_doc: 100,
            doc_count: 40,
            sum_total_term_freq: 40,
            sum_doc_freq: 40
        }
    );
}

/// Every document of froe's sessions, through the leaf it falls in: live
/// unless deleted, its `body` norm, its doc values and its stored `:path`.
#[test]
fn froe_written_sessions_read_each_document_through_its_leaf() {
    let directory = written_sessions();
    let reader = open(&directory);
    for n in 0..DOCUMENTS {
        let global = i32::try_from(n).expect("small");
        let (ord, local) = reader.composite().leaf_of(global).expect("a leaf");
        let leaf = reader.leaf(ord).expect("the leaf");
        assert_eq!(leaf.doc_base() + local, global);
        assert_eq!(leaf.is_live(local), !DELETED.contains(&n), "{n}");
        let norms = leaf.norms("body").expect("norms").expect("body norms");
        let count = u32::try_from(body_words(n).len()).expect("small");
        assert_eq!(
            norms.get(local).expect("a norm"),
            i64::from(norm_byte(1.0, count) as i8),
            "{n}"
        );
        let longs = leaf
            .numeric_doc_values(":dvlong")
            .expect("numeric")
            .expect("a numeric field");
        assert_eq!(
            longs.get(local).expect("a value"),
            long_value(n).unwrap_or(0)
        );
        let mut with_long = leaf
            .docs_with_field(":dvlong")
            .expect("bits")
            .expect("bits");
        assert_eq!(
            with_long.get(local).expect("a bit"),
            long_value(n).is_some()
        );
        let strings = leaf
            .sorted_doc_values(":dvstr")
            .expect("sorted")
            .expect("a sorted field");
        let ord = strings.ord(local).expect("an ordinal");
        assert_eq!(
            strings.lookup_ord(ord).expect("a value"),
            format!("s{}", n % 7).into_bytes()
        );
        assert_eq!(
            stored_text(leaf.segment(), local, ":path"),
            Some(format!("/content/n{n}"))
        );
        assert_eq!(
            reader.document(global).expect("a document"),
            leaf.document(local).expect("a document")
        );
    }
}

/// What a leaf answers for fields without norms, without terms, or with
/// doc values of another type, and documents outside the composite.
#[test]
fn froe_written_sessions_answer_lucene_s_nulls() {
    let directory = written_sessions();
    let reader = open(&directory);
    for leaf in reader.leaves() {
        // No norms where the field omits them, nothing by the wrong type
        // or for a field without doc values (`getDVField`).
        assert!(leaf.norms(":path").expect("no norms").is_none());
        assert!(leaf.norms("absent").expect("no field").is_none());
        assert!(leaf.numeric_doc_values(":dvstr").expect("wrong").is_none());
        assert!(leaf.sorted_doc_values(":dvlong").expect("wrong").is_none());
        assert!(leaf.binary_doc_values(":dvstr").expect("wrong").is_none());
        assert!(leaf.sorted_set_doc_values("body").expect("none").is_none());
        assert_eq!(leaf.doc_values_type(":dvstr"), Some(DocValuesType::Sorted));
        assert_eq!(leaf.doc_values_type("body"), None);
        assert!(leaf.terms("keep").expect("no terms").is_none());
        assert_eq!(
            leaf.field("body").map(|field| field.name.as_str()),
            Some("body")
        );
    }
    assert!(matches!(reader.document(100), Err(SearchError::Corrupt(_))));
    assert!(matches!(reader.document(-1), Err(SearchError::Corrupt(_))));
}

/// The fields of froe's sessions, merged: numbered as the writer numbered
/// them, indexed where a leaf indexes them.
#[test]
fn froe_written_sessions_merge_their_indexed_fields() {
    let directory = written_sessions();
    let reader = open(&directory);
    // `keep` is stored only, the doc-values fields are not indexed, and
    // `late` is indexed in the second leaf alone.
    assert_eq!(
        reader
            .indexed_fields()
            .expect("the fields")
            .iter()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
        hash_set_order(&[":path", "body", "late"])
    );
    let merged: Vec<(String, i32, bool)> = reader
        .merged_field_infos()
        .expect("merged")
        .into_iter()
        .map(|field| (field.name, field.number, field.indexed))
        .collect();
    let names: Vec<&str> = merged.iter().map(|(name, _, _)| name.as_str()).collect();
    // Numbered as the first document met them: document 0 has no
    // `:dvlong`.
    assert_eq!(
        names,
        [":path", "body", ":dvstr", "keep", ":dvlong", "late"]
    );
}

/// `postings` of an enum not positioned on a term is the misuse answer;
/// once positioned it reads.
#[test]
fn an_unpositioned_terms_enum_answers_postings_as_misuse() {
    let directory = written_sessions();
    let reader = open(&directory);
    let leaf = reader.leaf(0).expect("a leaf");
    let mut terms = leaf.terms("body").expect("terms").expect("body terms");
    assert!(matches!(
        terms.postings(PostingsFlags::Frequencies),
        Err(SearchError::Corrupt(_))
    ));
    assert!(terms.seek_exact(b"twice").expect("a seek"));
    {
        let mut postings = terms
            .postings(PostingsFlags::Frequencies)
            .expect("postings");
        assert_eq!(postings.next_doc().expect("a document"), 0);
        assert_eq!(postings.freq(), 2);
    }
    assert!(!terms.seek_exact(b"zzz").expect("a seek"));
    assert!(matches!(
        terms.postings(PostingsFlags::Documents),
        Err(SearchError::Corrupt(_))
    ));
}

// ---------------------------------------------------------------------------
// Lucene's own merged commit.

/// `lucene-incremental/merge/20`, as its script wrote it: `_c` merged from
/// the first twelve sessions (`/n0`–`/n11`, `/n1` rewritten, `/n2`
/// deleted and purged by the merge) with `/n0` deleted after it, then one
/// flushed segment per `/m12`–`/m19`. Fields: `:path` and `f`
/// (`StringField`, `DOCS_ONLY`), `body` (`TextField`, whitespace
/// analysed), `keep` (stored only, in `_c`).
#[test]
fn lucene_s_merged_commit_sums_its_statistics_over_the_leaves() {
    let directory = fixture("lucene-incremental/merge/20");
    let reader = open(&directory);
    assert_lucene_merge_20(&reader);
}

/// Everything `merge/20` answers.
fn assert_lucene_merge_20(reader: &IndexReaderView<'_>) {
    assert_lucene_merge_20_statistics(reader);
    assert_lucene_merge_20_fields(reader);
}

/// `merge/20`'s statistics, derived from its script.
fn assert_lucene_merge_20_statistics(reader: &IndexReaderView<'_>) {
    assert_eq!(reader.composite().commit().generation, 20);
    assert_eq!(reader.leaf_count(), 9);
    assert_eq!((reader.max_doc(), reader.num_docs()), (19, 18));
    let statistics = |field: &str, term: &str| {
        let found = reader
            .term_statistics(field, term.as_bytes())
            .expect("statistics");
        (found.doc_freq, found.total_term_freq)
    };
    // `word` in `/n0`, `/n3`–`/n11`: `/n0` deleted but counted.
    assert_eq!(statistics("body", "word"), (10, 10));
    assert_eq!(statistics("body", "more"), (8, 8));
    assert_eq!(statistics("body", "rewritten"), (1, 1));
    assert_eq!(statistics("body", "0"), (1, 1));
    assert_eq!(statistics(":path", "/n0"), (1, -1));
    // Purged by the merge.
    assert_eq!(statistics(":path", "/n2"), (0, 0));
    assert_eq!(statistics("f", "again"), (1, -1));
    assert_eq!(statistics("f", "v1"), (0, 0));
    assert_eq!(statistics("keep", "s0"), (0, 0));
    // Every document has two `body` terms but `/n1`, which has one.
    assert_eq!(
        reader.collection_statistics("body"),
        CollectionStatistics {
            max_doc: 19,
            doc_count: 19,
            sum_total_term_freq: 37,
            sum_doc_freq: 37
        }
    );
    for field in [":path", "f"] {
        assert_eq!(
            reader.collection_statistics(field),
            CollectionStatistics {
                max_doc: 19,
                doc_count: 19,
                sum_total_term_freq: -1,
                sum_doc_freq: 19
            },
            "{field}"
        );
    }
    assert_eq!(
        reader.collection_statistics("keep"),
        CollectionStatistics {
            max_doc: 19,
            doc_count: 0,
            sum_total_term_freq: 0,
            sum_doc_freq: 0
        }
    );
}

/// `merge/20`'s indexed fields and leaves.
fn assert_lucene_merge_20_fields(reader: &IndexReaderView<'_>) {
    // Not name order: the `HashSet`'s.
    let fields: Vec<String> = reader
        .indexed_fields()
        .expect("the fields")
        .iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(fields, ["f", ":path", "body"]);
    assert_eq!(fields, hash_set_order(&[":path", "f", "body"]));
    let first = reader.leaf(0).expect("the merged leaf");
    assert!(!first.is_live(4));
    assert!(first.norms("body").expect("norms").is_some());
    assert!(first.norms(":path").expect("none").is_none());
    assert_eq!(
        stored_text(first.segment(), 4, ":path").as_deref(),
        Some("/n0")
    );
    let last = reader.leaf(8).expect("the last leaf");
    assert_eq!((last.doc_base(), last.max_doc()), (18, 1));
    assert!(reader.leaf(9).is_none());
}

// ---------------------------------------------------------------------------
// Through `OakDirectory`.

/// A store whose `/lucene` definition holds `:data` with `files`.
fn store(
    files: &BTreeMap<String, Vec<u8>>,
) -> (
    crate::writer::memory_segments::MemorySegments,
    crate::segment::record::RecordIdentifier,
) {
    let mut writer = crate::writer::content_edit::fixture::writer();
    let data = {
        let mut directory = OakDirectoryWriter::new(&mut writer, 4096, DirectoryListing::Saved);
        for (name, bytes) in files {
            directory
                .add_file(name, std::io::Cursor::new(bytes))
                .expect("a file");
        }
        directory.finish().expect(":data")
    };
    let node = |writer: &mut crate::writer::record_writer::RecordWriter<_>,
                mut properties: Vec<PropertyToWrite>,
                children: Vec<(String, crate::segment::record::RecordIdentifier)>| {
        sort_properties_for_template(&mut properties);
        let children = match children.len() {
            0 => ChildNodesToWrite::Zero,
            1 => {
                let (name, node) = children.into_iter().next().expect("one");
                ChildNodesToWrite::One { name, node }
            }
            _ => ChildNodesToWrite::Many(children),
        };
        writer
            .write_node(Some("nt:unstructured"), &[], &children, &properties)
            .expect("a node")
    };
    let lucene = writer.write_string("lucene").expect("a string");
    let definition = node(
        &mut writer,
        vec![PropertyToWrite {
            name: "type".to_owned(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(lucene),
        }],
        vec![(":data".to_owned(), data)],
    );
    let head = node(
        &mut writer,
        Vec::new(),
        vec![("lucene".to_owned(), definition)],
    );
    (writer.finish().expect("the store"), head)
}

/// Lucene's merged commit stored as Oak stores it, in 4 KiB chunks, reads
/// through `OakDirectory` as it reads from memory; the absent
/// `:suggest-data` opens no directory.
#[test]
fn a_definition_s_data_reads_through_oak_directory() {
    let files = fixture("lucene-incremental/merge/20").files;
    let (segments, head) = store(&files);
    let node = NodeState::new(&segments, head)
        .child_node("lucene")
        .expect("a read")
        .expect("the definition");
    let definition = IndexDefinition::read(&node, "/lucene").expect("the definition");
    let directory = open_index_directory(&segments, &node, &definition, ":data", None)
        .expect("the directory")
        .expect(":data");
    let reader = open(&directory);
    assert_lucene_merge_20(&reader);
    assert!(
        open_index_directory(&segments, &node, &definition, ":suggest-data", None)
            .expect("nothing to read")
            .is_none()
    );
}

// ---------------------------------------------------------------------------
// Falling back.

/// The reader opens every leaf's producers with the commit, so a leaf that
/// cannot be opened falls back, as `FindSegmentsFile` does, to the listed
/// commit before it: generation 20 needs `_k`, generation 19 (`merge/19`,
/// whose other files are the same) does not.
#[test]
fn a_commit_whose_leaf_cannot_open_falls_back_to_the_one_before() {
    let earlier = fixture("lucene-incremental/merge/19");
    let with_earlier = || {
        let mut directory = fixture("lucene-incremental/merge/20");
        directory.files.insert(
            commit_file_name(19),
            earlier.files[&commit_file_name(19)].clone(),
        );
        directory
    };
    let directory = with_earlier();
    assert_eq!(open(&directory).composite().commit().generation, 20);
    let mut missing = with_earlier();
    missing.files.remove("_k.cfs");
    let reader = open(&missing);
    assert_eq!(reader.composite().commit().generation, 19);
    assert_eq!((reader.leaf_count(), reader.max_doc()), (8, 18));
    let mut cut = with_earlier();
    let cfs = cut.files.get_mut("_k.cfs").expect("_k.cfs");
    let half = cfs.len() / 2;
    cfs.truncate(half);
    assert_eq!(open(&cut).composite().commit().generation, 19);
}

// ---------------------------------------------------------------------------
// `getMergedFieldInfos`.

fn info(name: &str, number: i32, indexed: bool, doc_values: Option<DocValuesType>) -> FieldInfo {
    FieldInfo {
        name: name.to_owned(),
        number,
        indexed,
        options: IndexOptions::Documents,
        omits_norms: true,
        store_payloads: false,
        doc_values,
        norms: None,
        doc_values_generation: -1,
        attributes: Vec::new(),
    }
}

/// The builder keeps a leaf's number when it is free, hands out the lowest
/// never-used number otherwise, walks each leaf in number order, ORs
/// `indexed`, and refuses a second doc-values type.
#[test]
fn merged_field_infos_renumber_as_the_builder_does() {
    let first = [
        info("b", 1, false, None),
        info("a", 0, true, Some(DocValuesType::Sorted)),
    ];
    let second = [
        info("c", 0, true, None),
        info("b", 2, true, Some(DocValuesType::Numeric)),
        info("d", 1, false, None),
        info("e", 5, true, None),
    ];
    let merged =
        merge_field_infos([first.iter().collect(), second.iter().collect()]).expect("the merge");
    assert_eq!(
        merged,
        [
            MergedField {
                name: "a".to_owned(),
                number: 0,
                indexed: true,
                doc_values: Some(DocValuesType::Sorted),
            },
            MergedField {
                name: "b".to_owned(),
                number: 1,
                indexed: true,
                doc_values: Some(DocValuesType::Numeric),
            },
            // `c` wanted 0 and `d` wanted 1: both taken, so the lowest
            // never handed out, in `c`, `d` order (the leaf's number order).
            MergedField {
                name: "c".to_owned(),
                number: 2,
                indexed: true,
                doc_values: None,
            },
            MergedField {
                name: "d".to_owned(),
                number: 3,
                indexed: false,
                doc_values: None,
            },
            MergedField {
                name: "e".to_owned(),
                number: 5,
                indexed: true,
                doc_values: None,
            },
        ]
    );
    let conflict = [info("a", 0, true, Some(DocValuesType::Numeric))];
    match merge_field_infos([first.iter().collect(), conflict.iter().collect()]) {
        Err(SearchError::Corrupt(message)) => assert_eq!(
            message,
            "cannot change DocValues type from SORTED to NUMERIC for field \"a\""
        ),
        other => panic!("{other:?}"),
    }
}

/// Lucene's sessions whose segments number their fields differently
/// (`fieldorder`): every name once, indexed where any leaf indexes it.
#[test]
fn lucene_s_differently_numbered_leaves_merge_their_fields() {
    let directory = fixture("lucene-incremental/fieldorder/13");
    let reader = open(&directory);
    let mut by_leaf: BTreeMap<String, bool> = BTreeMap::new();
    for leaf in reader.leaves() {
        for field in leaf.segment().field_infos().iter() {
            *by_leaf.entry(field.info.name.clone()).or_default() |= field.info.indexed;
        }
    }
    let merged = reader.merged_field_infos().expect("merged");
    let names: BTreeMap<String, bool> = merged
        .iter()
        .map(|field| (field.name.clone(), field.indexed))
        .collect();
    assert_eq!(names, by_leaf);
    assert_eq!(names.len(), merged.len());
    let numbers: BTreeSet<i32> = merged.iter().map(|field| field.number).collect();
    assert_eq!(numbers.len(), merged.len());
    let indexed: BTreeSet<String> = reader
        .indexed_fields()
        .expect("the fields")
        .iter()
        .map(str::to_owned)
        .collect();
    let expected: BTreeSet<String> = by_leaf
        .into_iter()
        .filter_map(|(name, indexed)| indexed.then_some(name))
        .collect();
    assert_eq!(indexed, expected);
}

// ---------------------------------------------------------------------------
// Corrupt input.

/// Reads everything the view offers of `directory`, whatever it answers.
fn exercise(directory: &MemoryDirectory) {
    let Ok(Some(reader)) = IndexReaderView::open(directory) else {
        return;
    };
    let _ = reader.term_statistics("body", b"word");
    let _ = reader.term_statistics("body", b"common");
    let _ = reader.collection_statistics("body");
    let _ = reader.indexed_fields();
    for leaf in reader.leaves() {
        for doc in 0..leaf.max_doc().min(8) {
            let _ = leaf.is_live(doc);
            let _ = leaf.document(doc);
            if let Ok(Some(norms)) = leaf.norms("body") {
                let _ = norms.get(doc);
            }
            if let Ok(Some(values)) = leaf.numeric_doc_values(":dvlong") {
                let _ = values.get(doc);
            }
        }
        if let Ok(Some(mut terms)) = leaf.terms("body") {
            for _ in 0..16 {
                match terms.next() {
                    Ok(Some(_)) => {}
                    _ => break,
                }
            }
        }
    }
}

/// Bytes of every file of Lucene's merged commit and of froe's sessions
/// flipped, and files cut short: each open is a reader or an error, never
/// a panic, a runaway allocation or a loop.
#[test]
fn corrupt_input_is_an_error_not_a_panic() {
    for directory in [fixture("lucene-incremental/merge/20"), written_sessions()] {
        for (name, bytes) in &directory.files {
            let stride = (bytes.len() / 40).max(1);
            for at in (0..bytes.len()).step_by(stride) {
                let mut corrupted = MemoryDirectory {
                    files: directory.files.clone(),
                };
                corrupted.files.get_mut(name).expect("the file")[at] ^= 0xff;
                exercise(&corrupted);
                if at % (stride * 5) == 0 {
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
}
