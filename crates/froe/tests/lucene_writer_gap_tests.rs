//! Token payloads and documents whose inversion throws, against the
//! segments Lucene 4.7.2's own `IndexWriter` (from `oak-lucene` 1.90.0, run
//! by the pinned image's JVM, `OakCodec`, compound files) wrote for the
//! same documents: `fixtures/lucene-4-7-analysis-gap`, whose
//! `GenAnalysisGap.java` builds them with canned token streams.
//!
//! Every sub-file of the compound segment is compared, and the `.del`.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use froe::index::lucene::analysis::custom::{AnalysisError, JavaException};
use froe::index::lucene::codec::postings::IndexOptions;
use froe::index::lucene::codec::segment_info::SegmentDirectory;
use froe::index::lucene::compound::read_table_of_contents;
use froe::index::lucene::read::Reader;
use froe::index::lucene::writer::{Inversion, first_inversion_failure};
use froe::{
    DocValue, Document, LuceneField as Field, LuceneIndexWriter, Result, SortBudget, StoredValue,
    Token,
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

/// A working directory for the spills, removed with the test.
struct Workspace {
    path: std::path::PathBuf,
}

impl Workspace {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "froe-lucene-writer-gap-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create the workspace");
        Self { path }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A token without a payload.
fn t(term: &str, increment: i32, start: i32, end: i32) -> Token {
    Token::new(term.as_bytes().to_vec(), increment, start, end)
}

/// A token with a payload.
fn p(term: &str, increment: i32, start: i32, end: i32, payload: &[u8]) -> Token {
    Token {
        payload: Some(payload.to_vec()),
        ..t(term, increment, start, end)
    }
}

/// An exception of `class_name`, as a stream throws it.
fn thrown(class_name: &str, message: &str) -> AnalysisError {
    AnalysisError::Java(JavaException {
        class_name: class_name.to_owned(),
        message: Some(message.to_owned()),
        exact_message: None,
        cause: None,
    })
}

/// The harness's `iae(after)`: what its canned stream throws after that
/// many tokens.
fn iae(after: usize) -> AnalysisError {
    thrown(
        "java.lang.IllegalArgumentException",
        &format!("canned after {after}"),
    )
}

/// The harness's text field: the canned tokens, the last one's end as the
/// final offset, and what the stream throws after them.
fn text(
    name: &str,
    options: IndexOptions,
    omit_norms: bool,
    tokens: Vec<Token>,
    failure: Option<AnalysisError>,
) -> Field {
    let mut field = Field::indexed(name, options, tokens);
    field.omit_norms = omit_norms;
    field.failure = failure;
    field
}

fn positions(name: &str, tokens: Vec<Token>, failure: Option<AnalysisError>) -> Field {
    text(
        name,
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        false,
        tokens,
        failure,
    )
}

fn offsets(name: &str, tokens: Vec<Token>, failure: Option<AnalysisError>) -> Field {
    text(
        name,
        IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets,
        true,
        tokens,
        failure,
    )
}

/// The document with `:path` first, a `StringField` stored.
fn doc(path: &str, fields: Vec<Field>) -> Document {
    let mut path_field = Field::indexed(
        ":path",
        IndexOptions::Documents,
        vec![t(path, 1, 0, path.len() as i32)],
    );
    path_field.omit_norms = true;
    path_field.stored = Some(StoredValue::Text(path.to_owned()));
    let mut document = Document::new().with(path_field);
    for field in fields {
        document = document.with(field);
    }
    document
}

/// The documents through froe's writer: the outcomes (`None` for one
/// indexed, the exception's message for one deleted) and the files.
fn write(name: &str, documents: &[Document]) -> (Vec<Option<String>>, Collected) {
    let workspace = Workspace::new(name);
    let mut writer = LuceneIndexWriter::new(
        Collected::default(),
        froe::RunLocation::new(&workspace.path, "writer"),
        SortBudget::of_bytes(16 * 1024 * 1024),
    );
    let mut outcomes = Vec::new();
    for document in documents {
        let outcome = writer.add_document(document).expect("add the document");
        let dry = first_inversion_failure(document);
        outcomes.push(match outcome {
            Inversion::Indexed => {
                assert!(dry.is_none(), "{name}: the dry run agrees");
                None
            }
            Inversion::Deleted(failure) => {
                assert_eq!(dry.as_ref(), Some(&failure), "{name}: the dry run agrees");
                let AnalysisError::Java(exception) = failure.error else {
                    panic!("a Java exception");
                };
                Some(format!(
                    "{}: {}",
                    exception.class_name,
                    exception.message.unwrap_or_default()
                ))
            }
        });
    }
    let (directory, _) = writer.finish().expect("finish");
    (outcomes, directory)
}

/// A compound file's sub-files by name, without the segment prefix.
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

/// froe's segment against the fixture's, sub-file by sub-file.
fn assert_matches_lucene(case: &str, ours: &Collected) {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lucene-4-7-analysis-gap")
        .join(case);
    let read = |name: &str| std::fs::read(fixture.join(name)).expect("read the fixture");
    let lucene_deletions = fixture.join("_0_1.del").exists().then(|| read("_0_1.del"));
    assert_eq!(
        ours.files.get("_0_1.del"),
        lucene_deletions.as_ref(),
        "{case}: the live documents"
    );
    let ours = sub_files(&ours.files["_0.cfe"], &ours.files["_0.cfs"]);
    let lucene = sub_files(&read("_0.cfe"), &read("_0.cfs"));
    assert_eq!(
        ours.keys().collect::<Vec<_>>(),
        lucene.keys().collect::<Vec<_>>(),
        "{case}: the sub-files"
    );
    for (name, bytes) in &lucene {
        assert!(ours[name] == *bytes, "{case}: {name} differs from Lucene's");
    }
}

/// Payloads of every length, an empty one (not stored), an offsets field
/// with payloads, a term with more than a block of positions in one
/// document (payload blocks in `.pay`) and one in more than a block of
/// documents (the skip data's payload byte counts).
#[test]
fn payloads_are_written_as_lucene_writes_them() {
    let mut body = vec![
        p("a", 1, 0, 1, &[1]),
        t("b", 1, 2, 3),
        p("a", 1, 4, 5, &[2, 3]),
        p("c", 1, 6, 7, &[]),
        p("c", 1, 8, 9, &[9]),
    ];
    for i in 0..300i32 {
        let bytes: Vec<u8> = (0..i % 4).map(|j| ((i + j) & 0xff) as u8).collect();
        body.push(p("e", 1, 10 + 2 * i, 11 + 2 * i, &bytes));
    }
    let mut documents = vec![doc(
        "/0",
        vec![
            positions("body", body, None),
            offsets(
                "title",
                vec![
                    p("x", 1, 0, 1, &[255]),
                    t("y", 1, 2, 3),
                    p("x", 1, 4, 6, &[7, 7]),
                ],
                None,
            ),
        ],
    )];
    for i in 1..200i32 {
        documents.push(doc(
            &format!("/{i}"),
            vec![positions(
                "body",
                vec![p("a", 1, 0, 1, &[(i & 0xff) as u8]), t("d", 1, 2, 3)],
                None,
            )],
        ));
    }
    let (outcomes, directory) = write("payloads", &documents);
    assert!(outcomes.iter().all(Option::is_none));
    assert_matches_lucene("payloads", &directory);
}

/// A negative increment in `b`: `:path` and `a`, before it in name order,
/// are inverted and `a` takes its norm; `b` keeps `b1`; `z` is not
/// reached; the doc value stays and the stored fields are an empty record.
#[test]
fn a_negative_increment_leaves_the_half_inverted_document_deleted() {
    let documents = [
        doc("/0", vec![positions("a", vec![t("one", 1, 0, 3)], None)]),
        doc(
            "/1",
            vec![
                positions("z", vec![t("z1", 1, 0, 2), t("z2", 1, 3, 5)], None),
                positions(
                    "b",
                    vec![t("b1", 1, 0, 2), t("b2", -1, 3, 5), t("b3", 1, 6, 8)],
                    None,
                ),
                positions("a", vec![t("a1", 1, 0, 2), t("a2", 1, 3, 5)], None),
                {
                    let mut field = Field::indexed("dv", IndexOptions::Documents, Vec::new());
                    field.indexed = false;
                    field.omit_norms = true;
                    field.doc_value = Some(DocValue::Numeric(7));
                    field
                },
                Field::stored("s", StoredValue::Text("stored".to_owned())),
            ],
        ),
        doc(
            "/2",
            vec![
                positions("a", vec![t("two", 1, 0, 3)], None),
                positions("b", vec![t("b9", 1, 0, 2)], None),
            ],
        ),
    ];
    let (outcomes, directory) = write("negative-increment", &documents);
    assert_eq!(
        outcomes,
        [
            None,
            Some(
                "java.lang.IllegalArgumentException: position increment must be >=0 (got -1) \
                 for field 'b'"
                    .to_owned()
            ),
            None
        ]
    );
    assert_matches_lucene("negative-increment", &directory);
}

/// A stream that throws in its second value of `m`, after two tokens: the
/// first value and those two are inverted; `n`, after `m` and met only
/// here, is a field without postings or norms.
#[test]
fn a_stream_that_throws_leaves_what_it_produced() {
    let documents = [
        doc("/0", vec![positions("m", vec![t("m0", 1, 0, 2)], None)]),
        doc(
            "/1",
            vec![
                positions("n", vec![t("n1", 1, 0, 2)], None),
                positions("m", vec![t("m1", 1, 0, 2), t("m2", 1, 3, 5)], None),
                positions("m", vec![t("m3", 1, 0, 2), t("m4", 1, 3, 5)], Some(iae(2))),
            ],
        ),
        doc("/2", vec![positions("m", vec![t("m1", 1, 0, 2)], None)]),
    ];
    let (outcomes, directory) = write("thrown", &documents);
    assert_eq!(
        outcomes[1].as_deref(),
        Some("java.lang.IllegalArgumentException: canned after 2")
    );
    assert_matches_lucene("thrown", &directory);
}

/// A payload met only in a failed document is stored when a later
/// document finishes the field (`hasPayloads` is sticky), and dropped
/// with the field info's flag when none does.
#[test]
fn a_payload_of_a_failed_document_counts_only_once_a_document_finishes_the_field() {
    for later in [true, false] {
        let mut documents = vec![
            doc("/0", vec![positions("p", vec![t("q", 1, 0, 1)], None)]),
            doc(
                "/1",
                vec![positions(
                    "p",
                    vec![p("q", 1, 0, 1, &[5]), p("r", 1, 2, 3, &[6])],
                    Some(iae(2)),
                )],
            ),
        ];
        if later {
            documents.push(doc("/2", vec![positions("p", vec![t("r", 1, 0, 1)], None)]));
        }
        let case = if later {
            "failed-payload-finished"
        } else {
            "failed-payload"
        };
        let (_, directory) = write(case, &documents);
        assert_matches_lucene(case, &directory);
    }
}

/// `DocInverterPerField`'s checks: a first increment of zero, offsets going
/// backwards on a field indexing them (and accepted on one that does not),
/// a position overflow, a stream throwing in `end()`, a
/// `NumberFormatException`, and offsets negative or inverted.
///
/// The fields are named in the order they first appear, so that froe's
/// field-number order of the postings is Lucene's name order.
#[test]
fn the_inverter_s_checks_delete_what_lucene_deletes() {
    let documents = [
        doc(
            "/0",
            vec![positions(
                "a",
                vec![t("f0", 0, 0, 2), t("f1", 1, 3, 5)],
                None,
            )],
        ),
        doc(
            "/1",
            vec![offsets("b", vec![t("o1", 1, 5, 6), t("o2", 1, 2, 3)], None)],
        ),
        doc(
            "/2",
            vec![positions(
                "b",
                vec![t("o1", 1, 5, 6), t("o2", 1, 2, 3)],
                None,
            )],
        ),
        doc(
            "/3",
            vec![positions(
                "c",
                vec![t("g1", i32::MAX, 0, 2), t("g2", 1, 3, 5)],
                None,
            )],
        ),
        doc(
            "/4",
            vec![positions(
                "d",
                vec![t("h1", 1, 0, 2), t("h2", 1, 3, 5)],
                Some(thrown("java.lang.IllegalArgumentException", "in end")),
            )],
        ),
        doc(
            "/5",
            vec![positions(
                "e",
                vec![t("k1", 1, 0, 2)],
                Some(thrown(
                    "java.lang.NumberFormatException",
                    "For input string: \"x\"",
                )),
            )],
        ),
        doc("/6", vec![offsets("b", vec![t("o3", 1, 0, 2)], None)]),
        doc("/7", vec![offsets("b", vec![t("o4", 1, -1, 2)], None)]),
        doc("/8", vec![offsets("b", vec![t("o5", 1, 3, 2)], None)]),
    ];
    let (outcomes, directory) = write("checks", &documents);
    let deleted: Vec<bool> = outcomes.iter().map(Option::is_some).collect();
    assert_eq!(
        deleted,
        [true, true, false, true, true, true, false, true, true]
    );
    assert_eq!(
        outcomes[0].as_deref(),
        Some(
            "java.lang.IllegalArgumentException: first position increment must be > 0 (got 0) \
             for field 'a'"
        )
    );
    assert_eq!(
        outcomes[1].as_deref(),
        Some(
            "java.lang.IllegalArgumentException: offsets must not go backwards startOffset=2 \
             is < lastStartOffset=5 for field 'b'"
        )
    );
    assert_eq!(
        outcomes[3].as_deref(),
        Some("java.lang.IllegalArgumentException: position overflow for field 'c'")
    );
    assert_matches_lucene("checks", &directory);
}

/// The only document fails: Lucene keeps the segment, its one document
/// deleted — through `addDocument` and `updateDocument` alike, the delete
/// term of the failed update never being applied.
#[test]
fn a_segment_whose_only_document_failed_is_kept() {
    let documents = [doc(
        "/0",
        vec![positions("m", vec![t("m1", 1, 0, 2)], Some(iae(1)))],
    )];
    let (outcomes, directory) = write("only-failed", &documents);
    assert!(outcomes[0].is_some());
    assert_matches_lucene("only-failed", &directory);
}

/// Fields numbered in an order that is not their name order — `zeta`
/// before `beta`, `Alpha` sorting before `alpha`, a non-ASCII name — are
/// written in name order, as `FreqProxTermsWriter.flush` sorts them. The
/// third document's stream throws at its negative increment, as the
/// image's `PositionIncrementAttributeImpl` does.
#[test]
fn postings_go_in_field_name_order_whatever_the_field_numbers() {
    let documents = [
        doc(
            "/0",
            vec![
                positions("zeta", vec![t("z1", 1, 0, 2), p("z2", 1, 3, 5, &[7])], None),
                offsets("beta", vec![t("b1", 1, 0, 2), t("b2", 1, 3, 5)], None),
            ],
        ),
        doc(
            "/1",
            vec![
                positions("\u{e9}t\u{e9}", vec![t("e1", 1, 0, 2)], None),
                positions("Alpha", vec![t("A1", 1, 0, 2), t("z1", 1, 3, 5)], None),
                positions("zeta", vec![t("z1", 1, 0, 2)], None),
            ],
        ),
        doc(
            "/2",
            vec![
                positions(
                    "mid",
                    vec![t("m1", 1, 0, 2)],
                    Some(thrown(
                        "java.lang.IllegalArgumentException",
                        "Increment must be zero or greater: got -1",
                    )),
                ),
                positions("alpha", vec![t("a1", 1, 0, 2)], None),
            ],
        ),
        doc(
            "/3",
            vec![
                offsets(
                    "beta",
                    vec![p("b1", 1, 0, 2, &[1, 2]), t("b3", 1, 3, 5)],
                    None,
                ),
                positions("mid", vec![t("m1", 1, 0, 2)], None),
                positions("alpha", vec![t("a1", 1, 0, 2), t("a2", 1, 3, 5)], None),
            ],
        ),
    ];
    let (outcomes, directory) = write("name-order", &documents);
    let deleted: Vec<bool> = outcomes.iter().map(Option::is_some).collect();
    assert_eq!(deleted, [false, false, true, false]);
    assert_matches_lucene("name-order", &directory);
}
