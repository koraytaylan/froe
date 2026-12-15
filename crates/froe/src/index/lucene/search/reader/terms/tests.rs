//! The terms reader against the documents its fixtures were written from:
//! froe-written segments of known documents — every index option,
//! payloads, overlapping tokens, multi-valued fields, an over-long term,
//! deleted documents, packed blocks in both `ForUtil` formats and a terms
//! dictionary floored many times over, as the plan 0009 corpus
//! (`tests/fixtures/lucene-writer-corpus.jsonl`) shapes them — in one
//! segment and across sessions with later deletions; Lucene's own
//! multi-segment commits against the whole-segment decoder; and corrupt
//! bytes.

use std::collections::BTreeMap;
use std::io::Write;

use super::{FieldTerms, SegmentTerms};
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::analysis::custom::AnalysisError;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::incremental::{
    MergePolicyChoice, SessionPlaces, WriterCall, WriterSettings, run_session,
};
use crate::index::lucene::search::api::{
    NO_MORE_DOCS, Postings, PostingsFlags, SearchError, SeekStatus, TermsEnum,
};
use crate::index::lucene::search::reader::segment::tests::fixture;
use crate::index::lucene::search::reader::segment::{
    CompositeSegments, MemoryDirectory, SegmentReader,
};
use crate::index::lucene::segment_reader::IndexFiles;
use crate::index::lucene::writer::{
    Document, Field, LuceneIndexWriter, MAXIMUM_TERM_LENGTH, SegmentCodec, StoredValue, Token,
};

/// One occurrence: position, start offset, end offset.
type Occurrence = (i32, i32, i32);

/// One document's postings of one term.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Posting {
    doc: i32,
    occurrences: Vec<Occurrence>,
}

/// Per field, per term, every document holding it (deleted ones too), in
/// document order.
type Expected = BTreeMap<String, BTreeMap<Vec<u8>, Vec<Posting>>>;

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

impl IndexFiles for MemoryDirectory {
    fn read_file(&self, name: &str) -> crate::error::Result<Vec<u8>> {
        self.files
            .get(name)
            .cloned()
            .ok_or_else(|| crate::Error::InvalidFormat {
                details: format!("no file {name}"),
            })
    }
}

/// A scratch directory of this test's own.
fn scratch(purpose: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "froe-terms-{purpose}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&path).expect("the scratch directory");
    path
}

/// Tokens one space apart, each with increment 1.
fn tokens(words: &[&str]) -> Vec<Token> {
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

fn field(name: &str, options: IndexOptions, tokens: Vec<Token>) -> Field {
    let mut field = Field::indexed(name, options, tokens);
    field.omit_norms = true;
    field
}

/// Document `n` of the corpus. Its fields:
///
/// * `:path`, `DOCS_ONLY`, stored — one term per document;
/// * `body`, with offsets: `common` everywhere (twice in every fifth
///   document), `w{n}` (thousands of terms under one prefix, so the
///   dictionary floors), and `mixed` once or twice in two documents of
///   three (deltas of 1 and 2, frequencies of 1 and 2: blocks of two bits,
///   `PACKED_SINGLE_BLOCK`);
/// * `payloaded`, with offsets and payloads on every other token;
/// * `freqs` (frequencies only) and `docs` (`DOCS_ONLY`);
/// * in the first documents, `tags` given twice with an overlapping token,
///   and `huge` with an over-long term whose position still counts;
/// * in every eleventh, from the fifth, a field whose analysis fails last:
///   the document is deleted, its other postings written.
fn corpus_document(n: usize) -> Document {
    let path = format!("/content/n{n}");
    let mut path_field = field(":path", IndexOptions::Documents, tokens(&[&path]));
    path_field.stored = Some(StoredValue::Text(path.clone()));
    let mut body = vec!["common".to_owned(), format!("w{n}")];
    if n.is_multiple_of(5) {
        body.push("common".to_owned());
    }
    for _ in 0..n % 3 {
        body.push("mixed".to_owned());
    }
    let body: Vec<&str> = body.iter().map(String::as_str).collect();
    let mut payloaded = tokens(&["p", &format!("q{}", n % 7), "p"]);
    for (at, token) in payloaded.iter_mut().enumerate() {
        if (n + at).is_multiple_of(2) {
            token.payload = Some(vec![u8::try_from(n % 251).expect("a byte"); 1 + n % 3]);
        }
    }
    let frequency = n % 4 + 1;
    let mut document = Document::new()
        .with(path_field)
        .with(field(
            "body",
            IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets,
            tokens(&body),
        ))
        .with(field(
            "payloaded",
            IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets,
            payloaded,
        ))
        .with(field(
            "freqs",
            IndexOptions::DocumentsAndFrequencies,
            tokens(&vec!["f"; frequency]),
        ))
        .with(field(
            "docs",
            IndexOptions::Documents,
            tokens(&[&format!("d{}", n % 10)]),
        ));
    if n < 6 {
        let mut first = tokens(&["red", "blue"]);
        first.push(Token::new(b"azure".to_vec(), 0, 4, 8));
        document = document
            .with(field(
                "tags",
                IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets,
                first,
            ))
            .with(field(
                "tags",
                IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets,
                tokens(&["green", "red"]),
            ));
        let long = "x".repeat(MAXIMUM_TERM_LENGTH + 1);
        document = document.with(field(
            "huge",
            IndexOptions::DocumentsAndFrequenciesAndPositions,
            tokens(&["short", &long, "after"]),
        ));
    }
    if n % 11 == 5 {
        let mut failing = field("zz-failing", IndexOptions::Documents, Vec::new());
        failing.failure = Some(AnalysisError::Unsupported("a failing analyzer".to_owned()));
        document = document.with(failing);
    }
    document
}

/// What Lucene's inverter makes of `documents` numbered from `first`:
/// positions continue across a field's values (gap 0), offsets past the
/// previous value's end plus 1, an over-long term skipped with its
/// position counted (`DocInverterPerField`).
fn invert(documents: &[Document], first: i32, expected: &mut Expected) {
    for (at, document) in documents.iter().enumerate() {
        let doc = first + i32::try_from(at).expect("a small number");
        let mut names: Vec<&str> = document.fields.iter().map(|f| f.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            let mut position = 0i32;
            let mut base = 0i32;
            let mut terms: BTreeMap<Vec<u8>, Vec<Occurrence>> = BTreeMap::new();
            for value in document.fields.iter().filter(|f| f.name == name) {
                for token in &value.tokens {
                    let mut at = position + token.position_increment;
                    if at > 0 {
                        at -= 1;
                    }
                    if token.bytes.len() <= MAXIMUM_TERM_LENGTH {
                        terms.entry(token.bytes.clone()).or_default().push((
                            at,
                            base + token.start_offset,
                            base + token.end_offset,
                        ));
                    }
                    position = at + 1;
                }
                position += value.final_position_increment;
                base += value.final_offset + 1;
            }
            for (term, occurrences) in terms {
                expected
                    .entry(name.to_owned())
                    .or_default()
                    .entry(term)
                    .or_default()
                    .push(Posting { doc, occurrences });
            }
        }
    }
}

/// `documents` written by froe's writer under `codec`, in one segment.
fn written(codec: SegmentCodec, documents: &[Document]) -> MemoryDirectory {
    let runs = scratch("runs");
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        RunLocation::new(&runs, "terms"),
        SortBudget::of_bytes(1 << 30),
    )
    .with_codec(codec);
    for document in documents {
        writer.add_document(document).expect("add");
    }
    let (directory, _) = writer.finish().expect("finish");
    let _ = std::fs::remove_dir_all(&runs);
    MemoryDirectory { files: directory.0 }
}

/// The flags that read all a field records.
fn richest(terms: &FieldTerms<'_>) -> PostingsFlags {
    if terms.has_offsets() {
        PostingsFlags::Offsets
    } else if terms.has_positions() {
        PostingsFlags::Positions
    } else {
        PostingsFlags::Frequencies
    }
}

/// Every live posting of a term, read whole.
fn read_postings(postings: &mut dyn Postings, positions: bool) -> Vec<Posting> {
    let mut read = Vec::new();
    while postings.next_doc().expect("a document") != NO_MORE_DOCS {
        let doc = postings.doc_id();
        let occurrences = if positions {
            (0..postings.freq())
                .map(|_| {
                    let position = postings.next_position().expect("a position");
                    (position, postings.start_offset(), postings.end_offset())
                })
                .collect()
        } else {
            vec![(-1, -1, -1); usize::try_from(postings.freq()).expect("a frequency")]
        };
        read.push(Posting { doc, occurrences });
    }
    assert_eq!(postings.doc_id(), NO_MORE_DOCS);
    assert_eq!(postings.next_doc().expect("still exhausted"), NO_MORE_DOCS);
    read
}

/// What a field's options let its postings show of `posting`.
fn shown(posting: &Posting, terms: &FieldTerms<'_>) -> Posting {
    let occurrences = if !terms.has_frequencies() {
        vec![(-1, -1, -1)]
    } else if !terms.has_positions() {
        vec![(-1, -1, -1); posting.occurrences.len()]
    } else if !terms.has_offsets() {
        posting
            .occurrences
            .iter()
            .map(|(position, _, _)| (*position, -1, -1))
            .collect()
    } else {
        posting.occurrences.clone()
    };
    Posting {
        doc: posting.doc,
        occurrences,
    }
}

/// Checks every field of `leaf` against `expected`: statistics, term order
/// through `next`, each term's statistics and live postings, every seek,
/// `advance`, and positions skipped over.
fn assert_leaf(leaf: &SegmentReader<'_>, expected: &Expected) {
    let terms = SegmentTerms::open(leaf).expect("the terms open");
    let with_terms: Vec<String> = terms
        .field_numbers()
        .map(|number| {
            let info = leaf.field_infos().by_number(number).expect("a field");
            info.info.name.clone()
        })
        .collect();
    let mut expected_names: Vec<&String> = expected.keys().collect();
    expected_names.sort_unstable();
    let mut names: Vec<&String> = with_terms.iter().collect();
    names.sort_unstable();
    assert_eq!(names, expected_names, "{}: fields with terms", leaf.name());
    for (name, expected_terms) in expected {
        let field = terms.terms(leaf, name).expect("the field's terms");
        assert_field(leaf, &field, name, expected_terms);
    }
    assert!(terms.terms(leaf, "absent").is_none());
    assert!(terms.terms(leaf, "zz-failing").is_none());
}

/// The occurrences of a term's postings, summed: its `totalTermFreq`.
fn occurrences(postings: &[Posting]) -> i64 {
    postings
        .iter()
        .map(|posting| posting.occurrences.len() as i64)
        .sum()
}

/// What the live documents of `postings` show through `field`.
fn live_postings(
    leaf: &SegmentReader<'_>,
    field: &FieldTerms<'_>,
    postings: &[Posting],
) -> Vec<Posting> {
    postings
        .iter()
        .filter(|posting| leaf.is_live(posting.doc))
        .map(|posting| shown(posting, field))
        .collect()
}

fn assert_field(
    leaf: &SegmentReader<'_>,
    field: &FieldTerms<'_>,
    name: &str,
    expected: &BTreeMap<Vec<u8>, Vec<Posting>>,
) {
    let context = format!("{} {name}", leaf.name());
    assert_statistics(field, expected, &context);
    let mut terms = field.iterator().expect("an enum");
    assert_eq!(terms.term(), b"");
    assert_enumeration(leaf, field, &mut terms, expected, &context);
    assert_seeks(&mut terms, expected, &context);
    if richest(field) >= PostingsFlags::Positions {
        assert_partial_positions(leaf, field, &mut terms, expected, &context);
    }
}

/// The field's statistics are its documents' sums.
fn assert_statistics(
    field: &FieldTerms<'_>,
    expected: &BTreeMap<Vec<u8>, Vec<Posting>>,
    context: &str,
) {
    let statistics = field.statistics();
    let mut documents: Vec<i32> = expected.values().flatten().map(|p| p.doc).collect();
    documents.sort_unstable();
    documents.dedup();
    assert_eq!(statistics.size, expected.len() as i64, "{context}: size");
    assert_eq!(
        statistics.sum_doc_freq,
        expected.values().map(|p| p.len() as i64).sum::<i64>(),
        "{context}: sumDocFreq"
    );
    assert_eq!(
        statistics.doc_count,
        i32::try_from(documents.len()).expect("a count"),
        "{context}: docCount"
    );
    let sum_total = if field.has_frequencies() {
        expected.values().map(|p| occurrences(p)).sum()
    } else {
        -1
    };
    assert_eq!(statistics.sum_total_term_freq, sum_total, "{context}");
}

/// Ordered `next`, with each term's statistics and live postings.
fn assert_enumeration(
    leaf: &SegmentReader<'_>,
    field: &FieldTerms<'_>,
    terms: &mut dyn TermsEnum,
    expected: &BTreeMap<Vec<u8>, Vec<Posting>>,
    context: &str,
) {
    let flags = richest(field);
    let positions = flags >= PostingsFlags::Positions;
    for (seen, (term, postings)) in expected.iter().enumerate() {
        let next = terms.next().expect("a term").map(<[u8]>::to_vec);
        assert_eq!(
            next.as_deref(),
            Some(term.as_slice()),
            "{context}: term order"
        );
        assert_eq!(terms.term(), term.as_slice());
        assert_eq!(
            terms.doc_freq(),
            postings.len() as i32,
            "{context}: docFreq"
        );
        let total = if field.has_frequencies() {
            occurrences(postings)
        } else {
            -1
        };
        assert_eq!(terms.total_term_freq(), total, "{context}: totalTermFreq");
        let live = live_postings(leaf, field, postings);
        let mut read = terms.postings(flags).expect("postings");
        assert_eq!(read.cost(), postings.len() as i64);
        assert_eq!(read.doc_id(), -1);
        assert_eq!(read_postings(read.as_mut(), positions), live, "{context}");
        drop(read);
        let mut documents = terms.postings(PostingsFlags::Documents).expect("docs");
        let mut ids = Vec::new();
        while documents.next_doc().expect("a document") != NO_MORE_DOCS {
            ids.push(documents.doc_id());
        }
        let live_ids: Vec<i32> = live.iter().map(|posting| posting.doc).collect();
        assert_eq!(ids, live_ids, "{context}: documents only");
        drop(documents);
        if seen.is_multiple_of(97) || postings.len() > 100 {
            assert_advance(terms, flags, &live, context);
        }
    }
    assert_eq!(
        terms.next().expect("the end"),
        None,
        "{context}: past the end"
    );
    assert_eq!(terms.next().expect("still the end"), None);
    assert_eq!(terms.term(), b"");
}

/// Every seek: each term exactly; just after each, its successor; just
/// before each, nothing exact; before the first; past the last.
fn assert_seeks(
    terms: &mut dyn TermsEnum,
    expected: &BTreeMap<Vec<u8>, Vec<Posting>>,
    context: &str,
) {
    let keys: Vec<&Vec<u8>> = expected.keys().collect();
    for (at, term) in keys.iter().enumerate() {
        assert!(
            terms.seek_exact(term).expect("a seek"),
            "{context}: seekExact"
        );
        assert_eq!(terms.term(), term.as_slice());
        assert_eq!(terms.doc_freq(), expected[*term].len() as i32);
        let mut after = (*term).clone();
        after.push(0);
        let status = terms.seek_ceil(&after).expect("a seek");
        match keys.get(at + 1) {
            Some(successor) if **successor == after => assert_eq!(status, SeekStatus::Found),
            Some(successor) => {
                assert_eq!(status, SeekStatus::NotFound, "{context}: after {term:?}");
                assert_eq!(terms.term(), successor.as_slice());
                let following = terms.next().expect("a term").map(<[u8]>::to_vec);
                assert_eq!(following.as_ref(), keys.get(at + 2).copied());
            }
            None => assert_eq!(status, SeekStatus::End, "{context}: after the last"),
        }
        let mut before = (*term).clone();
        if let Some(last) = before.last_mut().filter(|last| **last > 0) {
            *last -= 1;
            before.extend_from_slice(&[0xff; 3]);
            if !expected.contains_key(&before) {
                assert!(!terms.seek_exact(&before).expect("a seek"));
            }
        }
    }
    let first = if keys.first().is_some_and(|first| first.is_empty()) {
        SeekStatus::Found
    } else {
        SeekStatus::NotFound
    };
    assert_eq!(terms.seek_ceil(b"").expect("a seek"), first);
    assert_eq!(terms.term(), keys[0].as_slice());
    assert_eq!(
        terms.seek_ceil(&[0xff; 4]).expect("a seek"),
        SeekStatus::End
    );
    assert_eq!(terms.next().expect("the end"), None);
}

/// Positions read for only some documents, and only partly: the rest are
/// skipped on the way to the next document's.
fn assert_partial_positions(
    leaf: &SegmentReader<'_>,
    field: &FieldTerms<'_>,
    terms: &mut dyn TermsEnum,
    expected: &BTreeMap<Vec<u8>, Vec<Posting>>,
    context: &str,
) {
    for (term, postings) in expected.iter().filter(|(_, p)| p.len() > 3).take(3) {
        assert!(terms.seek_exact(term).expect("a seek"));
        let mut read = terms.postings(richest(field)).expect("postings");
        for (index, posting) in live_postings(leaf, field, postings).iter().enumerate() {
            assert_eq!(read.next_doc().expect("a document"), posting.doc);
            let wanted = match index % 3 {
                0 => 0,
                1 => 1,
                _ => posting.occurrences.len(),
            };
            for occurrence in posting.occurrences.iter().take(wanted) {
                let position = read.next_position().expect("a position");
                let got = (position, read.start_offset(), read.end_offset());
                assert_eq!(&got, occurrence, "{context}: skipped positions");
            }
        }
        assert_eq!(read.next_doc().expect("the end"), NO_MORE_DOCS);
    }
}

/// `advance` to every few documents lands on the first live one at or
/// after the target, its positions intact.
fn assert_advance(terms: &dyn TermsEnum, flags: PostingsFlags, live: &[Posting], context: &str) {
    let Some(last) = live.last() else {
        return;
    };
    let mut read = terms.postings(flags).expect("postings");
    let mut target = 0;
    while target <= last.doc + 1 {
        let landed = read.advance(target).expect("an advance");
        let wanted = live.iter().find(|posting| posting.doc >= target);
        assert_eq!(landed, wanted.map_or(NO_MORE_DOCS, |p| p.doc), "{context}");
        if let Some(posting) = wanted.filter(|_| flags >= PostingsFlags::Positions) {
            let position = read.next_position().expect("a position");
            assert_eq!(
                position, posting.occurrences[0].0,
                "{context}: after advance"
            );
        }
        if landed == NO_MORE_DOCS {
            return;
        }
        target = landed + 1 + landed % 13;
    }
}

/// One froe-written segment per codec Oak selects: thousands of documents,
/// a floored dictionary, packed blocks in both formats, payloads,
/// overlapping tokens, an over-long term and deleted documents.
#[test]
fn a_written_segment_reads_back_as_its_documents() {
    let documents: Vec<Document> = (0..2600).map(corpus_document).collect();
    let mut expected = Expected::new();
    invert(&documents, 0, &mut expected);
    assert!(expected["body"].len() > 2000);
    assert!(expected["body"][b"common".as_slice()].len() > 2 * 128);
    for codec in [SegmentCodec::Oak, SegmentCodec::Lucene46] {
        let directory = written(codec, &documents);
        let composite = CompositeSegments::open(&directory)
            .expect("the commit opens")
            .expect("a commit");
        let leaf = &composite.leaves()[0];
        assert!(leaf.live_documents().has_deletions());
        assert!(!leaf.is_live(5) && leaf.is_live(4));
        assert_leaf(leaf, &expected);
    }
}

/// A small segment, read field by field with fixed answers, so the model
/// itself is checked: positions across values, the overlap, the skipped
/// term, offsets past a value's end.
#[test]
fn positions_and_offsets_follow_lucene_s_inverter() {
    let documents: Vec<Document> = (0..6).map(corpus_document).collect();
    let directory = written(SegmentCodec::Oak, &documents);
    let composite = CompositeSegments::open(&directory)
        .expect("the commit opens")
        .expect("a commit");
    let leaf = &composite.leaves()[0];
    let terms = SegmentTerms::open(leaf).expect("the terms open");
    let read_term = |field: &str, term: &[u8]| -> Vec<Posting> {
        let field = terms.terms(leaf, field).expect("the field");
        let mut terms = field.iterator().expect("an enum");
        assert!(terms.seek_exact(term).expect("a seek"));
        let mut postings = terms.postings(richest(&field)).expect("postings");
        read_postings(postings.as_mut(), true)
    };
    // `red` at 0 in the first value and at 3 in the second (the first
    // took two positions, `azure` sharing `blue`'s), its offsets past the
    // first value's end + 1.
    let red = read_term("tags", b"red");
    assert_eq!(red[0].occurrences, [(0, 0, 3), (3, 15, 18)]);
    assert_eq!(read_term("tags", b"azure")[0].occurrences, [(1, 4, 8)]);
    // The over-long term took position 1; `huge` records no offsets.
    let after = read_term("huge", b"after");
    assert_eq!(after[0].occurrences, [(2, -1, -1)]);
    assert_eq!(after.len(), 5);
    // Document 5 failed, so it is deleted from every term.
    assert!(!leaf.is_live(5));
    assert_eq!(red.len(), 5);
    let field = terms.terms(leaf, "tags").expect("the field");
    let mut enumerated = field.iterator().expect("an enum");
    assert!(enumerated.seek_exact(b"red").expect("a seek"));
    assert_eq!(enumerated.doc_freq(), 6);
    // Positions asked of a field without them: Lucene's phrase error.
    let docs = terms.terms(leaf, "docs").expect("the field");
    let mut enumerated = docs.iterator().expect("an enum");
    assert!(enumerated.seek_exact(b"d1").expect("a seek"));
    match enumerated.postings(PostingsFlags::Positions) {
        Err(SearchError::NoPositions(message)) => assert_eq!(
            message,
            "field \"docs\" was indexed without position data; cannot run PhraseQuery (term=d1)"
        ),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("positions from a DOCS_ONLY field"),
    }
    assert_eq!(enumerated.total_term_freq(), -1);
}

/// Writes `sessions` through Lucene's session replay with no merges, and
/// answers the directory.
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

/// Three froe sessions: two add documents, each flushing a segment; the
/// third deletes documents of both by `:path`. Each leaf reads as the
/// documents it was written from, its deleted ones counted and skipped.
#[test]
fn froe_written_segments_read_back_across_sessions_with_deletions() {
    let documents: Vec<Document> = (0..400)
        .map(|n| {
            let mut document = corpus_document(n);
            document.fields.retain(|field| field.name != "zz-failing");
            document
        })
        .collect();
    let add = |range: std::ops::Range<usize>| -> Vec<WriterCall> {
        range
            .map(|n| WriterCall::Add {
                path: format!("/content/n{n}"),
                document: documents[n].clone(),
            })
            .collect()
    };
    let deleted = [3usize, 150, 299, 300, 333, 399];
    let delete_calls = deleted
        .iter()
        .map(|n| WriterCall::DeleteTerm {
            path: format!("/content/n{n}"),
        })
        .collect();
    let directory = sessions(&[add(0..300), add(300..400), delete_calls]);
    let composite = CompositeSegments::open(&directory)
        .expect("the commit opens")
        .expect("a commit");
    assert_eq!(composite.leaves().len(), 2);
    for (leaf, range) in composite.leaves().iter().zip([0..300usize, 300..400]) {
        let mut expected = Expected::new();
        invert(&documents[range.clone()], 0, &mut expected);
        for n in deleted.into_iter().filter(|n| range.contains(n)) {
            let local = i32::try_from(n).expect("small") - leaf.doc_base();
            assert!(!leaf.is_live(local), "{n}");
        }
        assert_leaf(leaf, &expected);
    }
}

/// Lucene's own commits — a merged segment with a later deletion and
/// eight flushed ones, a loose merged segment, Oak's sample — read as the
/// whole-segment decoder reads them, deleted documents skipped.
#[test]
fn lucene_s_commits_read_as_the_whole_segment_decoder_reads_them() {
    for name in [
        "lucene-incremental/merge/20",
        "lucene-incremental/merge/24",
        "lucene-4-7-sample-index",
    ] {
        let directory = fixture(name);
        let composite = CompositeSegments::open(&directory)
            .expect("the commit opens")
            .expect("a commit");
        for leaf in composite.leaves() {
            let oracle =
                crate::index::lucene::segment_reader::SegmentFiles::open(&directory, leaf.entry())
                    .expect("the oracle opens");
            let fields = oracle.field_infos().expect("fields");
            let mut expected = Expected::new();
            for field in oracle.fields_with_terms(&fields).expect("fields") {
                for term in oracle.terms(&fields, &field).expect("terms") {
                    let postings = term
                        .postings
                        .iter()
                        .map(|posting| Posting {
                            doc: posting.document,
                            occurrences: if posting.positions.is_empty() {
                                vec![(-1, -1, -1); posting.frequency as usize]
                            } else {
                                posting
                                    .positions
                                    .iter()
                                    .map(|p| (p.position, p.start_offset, p.end_offset))
                                    .collect()
                            },
                        })
                        .collect();
                    expected
                        .entry(field.clone())
                        .or_default()
                        .insert(term.term, postings);
                }
            }
            assert!(!expected.is_empty(), "{name} {}", leaf.name());
            assert_leaf(leaf, &expected);
        }
    }
}

/// Reads everything the terms reader reads of `directory`, whatever it
/// answers.
fn exercise(directory: &MemoryDirectory) {
    let Ok(Some(composite)) = CompositeSegments::open(directory) else {
        return;
    };
    for leaf in composite.leaves() {
        let Ok(terms) = SegmentTerms::open(leaf) else {
            continue;
        };
        let names: Vec<String> = terms
            .field_numbers()
            .filter_map(|number| leaf.field_infos().by_number(number))
            .map(|info| info.info.name.clone())
            .collect();
        for name in names {
            let Some(field) = terms.terms(leaf, &name) else {
                continue;
            };
            let _ = field.statistics();
            let Ok(mut enumerated) = field.iterator() else {
                continue;
            };
            for target in [b"".as_slice(), b"common", b"w1", b"\xff"] {
                let _ = enumerated.seek_ceil(target);
            }
            let _ = enumerated.seek_ceil(b"");
            for _ in 0..400 {
                if !matches!(enumerated.next(), Ok(Some(_))) {
                    break;
                }
                let _ = enumerated.doc_freq();
                if let Ok(mut postings) = enumerated.postings(richest(&field)) {
                    drain(postings.as_mut());
                }
            }
        }
    }
}

/// Reads up to 300 documents of `postings` and a few positions of each,
/// stopping at the first error.
fn drain(postings: &mut dyn Postings) {
    for _ in 0..300 {
        match postings.next_doc() {
            Ok(doc) if doc != NO_MORE_DOCS => {}
            _ => return,
        }
        for _ in 0..postings.freq().min(8) {
            if postings.next_position().is_err() {
                return;
            }
        }
    }
}

/// Bytes of every file of a froe-written segment — packed blocks, payloads
/// and offsets — flipped, and files cut short: each is an answer or an
/// error, never a panic, a runaway allocation or a loop.
#[test]
fn corrupt_input_is_an_error_not_a_panic() {
    let documents: Vec<Document> = (0..140).map(corpus_document).collect();
    let directory = written(SegmentCodec::Oak, &documents);
    for (name, bytes) in &directory.files {
        let stride = (bytes.len() / 200).max(1);
        for at in (0..bytes.len()).step_by(stride) {
            for mutation in [0xffu8, 0x01] {
                let mut corrupted = MemoryDirectory {
                    files: directory.files.clone(),
                };
                corrupted.files.get_mut(name).expect("the file")[at] ^= mutation;
                exercise(&corrupted);
            }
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

    // And the enum asked for postings on no term.
    let composite = CompositeSegments::open(&directory)
        .expect("the commit opens")
        .expect("a commit");
    let leaf = &composite.leaves()[0];
    let terms = SegmentTerms::open(leaf).expect("the terms open");
    let field = terms.terms(leaf, "body").expect("the field");
    let mut enumerated = field.iterator().expect("an enum");
    assert!(matches!(
        enumerated.postings(PostingsFlags::Documents),
        Err(SearchError::Corrupt(_))
    ));
    assert_eq!(
        enumerated.seek_ceil(&[0xff]).expect("a seek"),
        SeekStatus::End
    );
    assert!(enumerated.postings(PostingsFlags::Documents).is_err());
}

#[test]
fn duplicate_and_overflow_doc_deltas_return_corrupt_error() {
    use crate::index::lucene::compound::read_table_of_contents;
    use crate::index::lucene::read::Reader;

    let docs: Vec<Document> = (0..6)
        .map(|_| Document::new().with(field("f", IndexOptions::Documents, tokens(&["a"]))))
        .collect();
    let directory = written(SegmentCodec::Oak, &docs);
    let entries_bytes = directory.files.get("_0.cfe").expect(".cfe");
    let compound_bytes = directory.files.get("_0.cfs").expect(".cfs");
    let toc = read_table_of_contents(
        &mut Reader::new(
            std::io::Cursor::new(entries_bytes),
            "_0.cfe",
            entries_bytes.len() as u64,
        ),
        compound_bytes.len() as i64,
    )
    .expect("toc");
    let doc_entry = toc
        .entries
        .iter()
        .find(|entry| entry.name.strip_suffix(".doc").is_some())
        .expect("a .doc entry");
    let doc_end = usize::try_from(doc_entry.offset + doc_entry.length).expect("doc end");

    // Duplicate doc delta: [delta0=0, delta1=1, ...] -> [0, 0, ...]
    let mut dup_dir = MemoryDirectory {
        files: directory.files.clone(),
    };
    let dup_cfs = dup_dir.files.get_mut("_0.cfs").expect(".cfs");
    assert_eq!(
        &dup_cfs[doc_end - 6..doc_end],
        &[0x00, 0x01, 0x01, 0x01, 0x01, 0x01]
    );
    dup_cfs[doc_end - 5] = 0x00;

    let composite = CompositeSegments::open(&dup_dir)
        .expect("commit")
        .expect("some commit");
    let leaf = &composite.leaves()[0];
    let terms = SegmentTerms::open(leaf).expect("terms");
    let field_terms = terms.terms(leaf, "f").expect("f");
    let mut enumerated = field_terms.iterator().expect("enum");
    assert!(matches!(enumerated.next(), Ok(Some(b"a"))));
    let mut postings = enumerated
        .postings(PostingsFlags::Documents)
        .expect("postings");
    assert_eq!(postings.next_doc().expect("first doc"), 0);
    assert!(matches!(postings.next_doc(), Err(SearchError::Corrupt(_))));

    // Overflow doc delta: 128 docs -> single ForUtil packed block (1 byte width + 16 bytes data).
    // Replace with ALL_VALUES_EQUAL (0) + VInt i32::MAX so the second doc overflows i32.
    let docs_128: Vec<Document> = (0..128)
        .map(|_| Document::new().with(field("f", IndexOptions::Documents, tokens(&["a"]))))
        .collect();
    let mut ovf_dir = written(SegmentCodec::Oak, &docs_128);
    let entries_bytes = ovf_dir.files.get("_0.cfe").expect(".cfe");
    let compound_bytes = ovf_dir.files.get("_0.cfs").expect(".cfs");
    let toc = read_table_of_contents(
        &mut Reader::new(
            std::io::Cursor::new(entries_bytes),
            "_0.cfe",
            entries_bytes.len() as u64,
        ),
        compound_bytes.len() as i64,
    )
    .expect("toc");
    let doc_entry = toc
        .entries
        .iter()
        .find(|entry| entry.name.strip_suffix(".doc").is_some())
        .expect("a .doc entry");
    let doc_end = usize::try_from(doc_entry.offset + doc_entry.length).expect("doc end");
    let ovf_cfs = ovf_dir.files.get_mut("_0.cfs").expect(".cfs");
    ovf_cfs[doc_end - 17..doc_end - 11].copy_from_slice(&[0x00, 0xff, 0xff, 0xff, 0xff, 0x07]);

    let composite = CompositeSegments::open(&ovf_dir)
        .expect("commit")
        .expect("some commit");
    let leaf = &composite.leaves()[0];
    let terms = SegmentTerms::open(leaf).expect("terms");
    let field_terms = terms.terms(leaf, "f").expect("f");
    let mut enumerated = field_terms.iterator().expect("enum");
    assert!(matches!(enumerated.next(), Ok(Some(b"a"))));
    let mut postings = enumerated
        .postings(PostingsFlags::Documents)
        .expect("postings");
    assert!(matches!(postings.next_doc(), Err(SearchError::Corrupt(_))));
}
