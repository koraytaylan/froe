//! Replays of the pinned image's `IndexWriter` sessions
//! (`tests/fixtures/lucene-incremental/IncProbe.java`, run by its
//! `run.sh` in the pinned image): each script's sessions, through
//! [`run_session`], must leave exactly the files Lucene left — the same
//! names and lengths, and the same bytes for every commit, generation,
//! segment-descriptor and deletions file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{MergePolicyChoice, SessionPlaces, WriterCall, WriterSettings, run_session};
use crate::error::{Error, Result};
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::segment_reader::IndexFiles;
use crate::index::lucene::writer::{DocValue, Document, Field, SegmentCodec, StoredValue, Token};

/// An in-memory directory.
#[derive(Default)]
pub(super) struct Memory {
    pub(super) files: BTreeMap<String, Vec<u8>>,
}

impl IndexFiles for Memory {
    fn read_file(&self, name: &str) -> Result<Vec<u8>> {
        self.files
            .get(name)
            .cloned()
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("no file {name}"),
            })
    }
}

pub(super) fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lucene-incremental")
}

/// `WhitespaceAnalyzer`.
fn whitespace_tokens(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (at, character) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        match (character.is_whitespace(), start) {
            (true, Some(from)) => {
                tokens.push(Token {
                    bytes: text.as_bytes()[from..at].to_vec(),
                    position_increment: 1,
                    start_offset: from as i32,
                    end_offset: at as i32,
                    payload: None,
                });
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    tokens
}

/// `StringField`: one token, documents only, no norms.
fn string_field(name: &str, value: &str, stored: bool) -> Field {
    let mut field = Field::indexed(
        name,
        IndexOptions::Documents,
        vec![Token {
            bytes: value.as_bytes().to_vec(),
            position_increment: 1,
            start_offset: 0,
            end_offset: value.len() as i32,
            payload: None,
        }],
    );
    field.omit_norms = true;
    if stored {
        field.stored = Some(StoredValue::Text(value.to_owned()));
    }
    field
}

/// A field carrying a doc value alone, as `NumericDocValuesField` and
/// `SortedDocValuesField` are.
fn doc_value_field(name: &str, value: DocValue) -> Field {
    let mut field = Field::stored(name, StoredValue::Text(String::new()));
    field.stored = None;
    field.doc_value = Some(value);
    field
}

/// One probe line's document.
pub(super) fn document(words: &[&str]) -> Document {
    let mut document = Document::new().with(string_field(":path", words[1], true));
    for spec in &words[2..] {
        let (kind, rest) = spec.split_once(':').expect("kind");
        let (name, value) = rest.split_once('=').expect("value");
        let field = match kind {
            "s" => string_field(name, value, false),
            "t" => Field::indexed(
                name,
                IndexOptions::DocumentsAndFrequenciesAndPositions,
                whitespace_tokens(&value.replace('_', " ")),
            ),
            "st" => Field::stored(name, StoredValue::Text(value.to_owned())),
            "n" => doc_value_field(name, DocValue::Numeric(value.parse().expect("a long"))),
            "d" => doc_value_field(name, DocValue::Sorted(value.as_bytes().to_vec())),
            "b" => doc_value_field(name, DocValue::Binary(value.as_bytes().to_vec())),
            "o" => Field::indexed(
                name,
                IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets,
                whitespace_tokens(&value.replace('_', " ")),
            ),
            "f" => Field::indexed(
                name,
                IndexOptions::DocumentsAndFrequencies,
                whitespace_tokens(&value.replace('_', " ")),
            ),
            "ss" => {
                // One `SortedSetDocValuesField` per value.
                for one in value.split(',') {
                    document = document.with(doc_value_field(
                        name,
                        DocValue::SortedSet(vec![one.as_bytes().to_vec()]),
                    ));
                }
                continue;
            }
            "p" => Field::indexed(
                name,
                IndexOptions::DocumentsAndFrequenciesAndPositions,
                payload_tokens(&value.replace('_', " ")),
            ),
            other => panic!("probe field kind {other}"),
        };
        document = document.with(field);
    }
    document
}

/// `WhitespaceTokenizer` then `DelimitedPayloadTokenFilter('|',
/// IdentityEncoder)`: each token's text after its `|` becomes its
/// payload, its offsets left as the tokenizer set them.
fn payload_tokens(text: &str) -> Vec<Token> {
    whitespace_tokens(text)
        .into_iter()
        .map(|mut token| {
            if let Some(at) = token.bytes.iter().position(|byte| *byte == b'|') {
                token.payload = Some(token.bytes[at + 1..].to_vec());
                token.bytes.truncate(at);
            }
            token
        })
        .collect()
}

/// What `STATE.txt` says of one close.
/// A probe close's `STATE.txt`: each file's length, and each segment's
/// name and descriptor timestamp, flushed or merged.
pub(super) struct State {
    pub(super) files: BTreeMap<String, u64>,
    pub(super) flushed: Vec<(String, i64)>,
    pub(super) merged: Vec<(String, i64)>,
}

pub(super) fn read_state(path: &Path) -> State {
    let text = std::fs::read_to_string(path).expect("STATE.txt");
    let mut state = State {
        files: BTreeMap::new(),
        flushed: Vec::new(),
        merged: Vec::new(),
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("file ") {
            let (name, length) = rest.rsplit_once(' ').expect("length");
            state
                .files
                .insert(name.to_owned(), length.parse().expect("number"));
        } else if let Some(rest) = line.strip_prefix("seg ") {
            let name = rest.split(' ').next().expect("name").to_owned();
            let timestamp: i64 = rest
                .rsplit_once("timestamp=")
                .expect("timestamp")
                .1
                .trim_end_matches('}')
                .parse()
                .expect("millis");
            if rest.contains("source=merge") {
                state.merged.push((name, timestamp));
            } else {
                state.flushed.push((name, timestamp));
            }
        }
    }
    state
}

/// Whether a file is compared byte for byte: all but a compound segment's
/// `.cfs` and `.cfe`, whose entry order is a hash set's. A loose
/// segment's files are, since the postings' field order, among others,
/// shows only in their bytes.
fn compared_exactly(name: &str) -> bool {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    name.starts_with("segments")
        || matches!(
            extension,
            Some(
                "del"
                    | "cfe"
                    | "cfs"
                    | "si"
                    | "doc"
                    | "pos"
                    | "pay"
                    | "tim"
                    | "tip"
                    | "fnm"
                    | "nvd"
                    | "nvm"
                    | "fdt"
                    | "fdx"
            )
        )
}

fn replay(script: &str, policy: MergePolicyChoice) {
    replay_in(&fixtures().join(script), script, policy, true);
}

/// Replays the script under `root`; `whole_compound` compares each
/// `.cfs` byte for byte too, not only its length.
/// The writer call a probe line `upd`, `add` or `del` stands for.
pub(super) fn call_of(words: &[&str]) -> Option<WriterCall> {
    let path = words[1].to_owned();
    match words[0] {
        "upd" => Some(WriterCall::Update {
            path,
            document: document(words),
        }),
        "add" => Some(WriterCall::Add {
            path,
            document: document(words),
        }),
        "del" => Some(WriterCall::DeleteSubtree { path }),
        _ => None,
    }
}

pub(super) fn replay_in(
    root: &Path,
    script: &str,
    policy: MergePolicyChoice,
    whole_compound: bool,
) {
    let text = std::fs::read_to_string(root.join("script")).expect("script");
    let scratch = std::env::temp_dir().join(format!(
        "froe-incremental-{script}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    let mut memory = Memory::default();
    let mut calls: Vec<WriterCall> = Vec::new();
    let mut closes = 0;
    let mut seen: Vec<String> = Vec::new();
    for line in super::ram_tests::expand(&text) {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[0] {
            "trace" => {}
            "open" => calls.clear(),
            "upd" | "add" | "del" => calls.extend(call_of(&words)),
            "close" => {
                closes += 1;
                let expected = read_state(&root.join(closes.to_string()).join("STATE.txt"));
                let mut timestamps = Vec::new();
                let fresh = |list: &[(String, i64)]| {
                    list.iter()
                        .filter(|(name, _)| !seen.contains(name))
                        .map(|(_, at)| *at)
                        .collect::<Vec<_>>()
                };
                let flushed = fresh(&expected.flushed);
                let merged = fresh(&expected.merged);
                // A flushed segment merged away in its own session left no
                // descriptor; any reading of the same length sizes it alike.
                if flushed.is_empty() {
                    timestamps.push(merged.first().copied().unwrap_or(0));
                }
                timestamps.extend(flushed);
                timestamps.extend(merged);
                seen.extend(expected.flushed.iter().map(|(name, _)| name.clone()));
                seen.extend(expected.merged.iter().map(|(name, _)| name.clone()));
                let session_scratch = scratch.join(closes.to_string());
                let settings = WriterSettings {
                    codec: SegmentCodec::Oak,
                    merge_policy: policy,
                    timestamps,
                    near_real_time: false,
                };
                let listing: Vec<String> = memory.files.keys().cloned().collect();
                let runs = RunLocation::new(&session_scratch, "runs");
                let budget = SortBudget::of_bytes(1 << 20);
                let outcome = run_session(
                    SessionPlaces {
                        files: &memory,
                        listing: &listing,
                        scratch: &session_scratch,
                        runs: &runs,
                        budget: &budget,
                    },
                    &calls,
                    &settings,
                )
                .unwrap_or_else(|error| panic!("{script} close {closes}: {error}"));
                for name in &outcome.removed {
                    memory.files.remove(name);
                }
                for (name, path) in &outcome.written {
                    memory
                        .files
                        .insert(name.clone(), std::fs::read(path).expect("written file"));
                }
                let lengths: BTreeMap<String, u64> = memory
                    .files
                    .iter()
                    .map(|(name, bytes)| (name.clone(), bytes.len() as u64))
                    .collect();
                assert_eq!(
                    lengths, expected.files,
                    "{script} close {closes}: files and lengths"
                );
                for (name, bytes) in &memory.files {
                    let compound = Path::new(name)
                        .extension()
                        .is_some_and(|extension| extension == "cfs");
                    let exact = compared_exactly(name) && (whole_compound || !compound);
                    if exact {
                        let oak = std::fs::read(root.join(closes.to_string()).join(name))
                            .expect("fixture file");
                        assert_eq!(bytes, &oak, "{script} close {closes}: {name}");
                    }
                }
            }
            other => panic!("probe command {other}"),
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}

/// Updates, a subtree delete that drops a segment, a session that changes
/// nothing, and one that empties an older segment.
#[test]
fn sessions_over_an_index_leave_lucene_s_files() {
    replay("basic", MergePolicyChoice::Tiered);
}

/// Fields the global numbering meets out of name order (`zz` before `aa`,
/// then `mm`, then `bb`), flushed and merged loose: Lucene writes every
/// segment's postings in field-name order, not field-number order.
#[test]
fn postings_go_in_field_name_order_whatever_the_numbers() {
    replay("fieldorder", MergePolicyChoice::Tiered);
}

/// A doc-value type the persisted index already gave a field: Oak's
/// `IndexWriter` reads it from every segment's `.fnm` at open, so a
/// later commit's document giving the field another type throws (and
/// stays deleted in the new segment) — an update's earlier document
/// (`/m`) stays live.
#[test]
fn a_doc_value_type_the_index_already_holds_wins_over_a_later_commit() {
    replay("dvtype", MergePolicyChoice::Tiered);
}

/// Twenty-four commits: the tenth segment merges all ten — compound, the
/// merge being under a tenth of the index — and later a delete against
/// the merged segment, then a second merge, loose.
#[test]
fn the_tiered_policy_merges_where_lucene_merges() {
    replay("merge", MergePolicyChoice::Tiered);
}

#[test]
fn scratch_directory_rejects_path_traversal_and_absolute_names() {
    use super::ScratchDirectory;
    use crate::index::lucene::codec::segment_info::SegmentDirectory;

    let temp_dir = std::env::temp_dir().join(format!(
        "froe_scratch_traversal_test_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);
    let mut scratch = ScratchDirectory::new(&temp_dir).expect("create scratch directory");

    for bad_name in [
        "/tmp/pwn_1.del",
        "../../../../tmp/pwn_1.del",
        "../outside.del",
        "sub/file.del",
        "sub\\file.del",
        "bad\0.del",
        ".",
        "..",
        "",
    ] {
        let mut callback_ran = false;
        let result = scratch.write_file(bad_name, &mut |sink| {
            callback_ran = true;
            std::io::Write::write_all(sink, b"evil")?;
            Ok(())
        });
        assert!(
            matches!(result, Err(Error::InvalidFormat { .. })),
            "expected InvalidFormat for {bad_name:?}, got {result:?}"
        );
        assert!(
            !callback_ran,
            "write callback must not run for invalid name {bad_name:?}"
        );
    }

    assert!(!Path::new("/tmp/pwn_1.del").exists());
    let _ = std::fs::remove_dir_all(&temp_dir);
}
