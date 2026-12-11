//! Postings whose `ForUtil` blocks take `PACKED_SINGLE_BLOCK`, read back
//! and merged (`lucene-4-7-codec.md` §6.1).
//!
//! `tests/fixtures/lucene-incremental/packed` is the pinned image's
//! `IndexWriter` over eleven sessions of 240 documents whose terms have
//! 128 or more documents or positions with small, uneven gaps: document
//! gaps of 1 and 2 and frequencies of 1 and 2 (2 bits), position deltas
//! of 0 and 9 (4 bits) and of 0 and 1 (1 bit), payload lengths 0 to 3
//! (2 bits). The tenth session's flush makes `TieredMergePolicy` merge
//! the ten segments, so the merge reads every such block back through
//! `segment_reader`; the eleventh deletes across the merged segment.
//!
//! Every fixture before this one kept each term under 128 documents and
//! 128 positions per segment, or gave it all-equal gaps (the `VInt` tail
//! or the all-equal escape), so no packed block ever reached
//! `segment_reader`, whose `read_block` decoded every width as `PACKED`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::tests::{Memory, call_of, fixtures, replay_in};
use super::{MergePolicyChoice, SessionPlaces, WriterSettings, latest_commit, run_session};
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::segment_reader::{DecodedPosition, SegmentFiles};
use crate::index::lucene::writer::{SegmentCodec, StoredValue};

/// The fields the script's documents carry, besides `:path`.
const FIELDS: [&str; 3] = ["body", "full", "pay"];

/// One document's positions, per (field, term).
type DocumentPostings = BTreeMap<(String, Vec<u8>), Vec<DecodedPosition>>;

/// Per live path, that document's postings.
type Postings = BTreeMap<String, DocumentPostings>;

fn script() -> String {
    std::fs::read_to_string(fixtures().join("packed/script")).expect("the packed script")
}

/// The postings a probe `add` line gives its document, from the line
/// alone: whitespace tokens of the value with `_` as space, offsets for
/// `o:`, `DelimitedPayloadTokenFilter('|')` payloads for `p:`.
fn expected_of(line: &str) -> (String, DocumentPostings) {
    let words: Vec<&str> = line.split_whitespace().collect();
    let mut terms = DocumentPostings::new();
    for spec in &words[2..] {
        let (kind, rest) = spec.split_once(':').expect("kind");
        let (name, value) = rest.split_once('=').expect("value");
        let mut start = 0usize;
        for (position, token) in value.split('_').enumerate() {
            let end = start + token.len();
            let (term, payload) = match (kind, token.split_once('|')) {
                ("p", Some((term, payload))) => (
                    term,
                    Some(payload.as_bytes().to_vec()).filter(|p| !p.is_empty()),
                ),
                _ => (token, None),
            };
            let (start_offset, end_offset) = if kind == "o" {
                (start as i32, end as i32)
            } else {
                (-1, -1)
            };
            terms
                .entry((name.to_owned(), term.as_bytes().to_vec()))
                .or_default()
                .push(DecodedPosition {
                    position: position as i32,
                    start_offset,
                    end_offset,
                    payload,
                });
            start = end + 1;
        }
    }
    (words[1].to_owned(), terms)
}

/// Every live document's postings in `segment`, keyed by its stored
/// `:path`, with each posting's document number checked by `check`.
fn read_postings(segment: &SegmentFiles, postings: &mut Postings, check: &dyn Fn(i32, &str)) {
    let fields = segment.field_infos().expect("field infos");
    let path_number = fields
        .iter()
        .find(|field| field.info.name == ":path")
        .expect(":path")
        .info
        .number;
    let paths: Vec<String> = segment
        .stored_documents()
        .expect("stored fields")
        .into_iter()
        .map(|document| {
            document
                .fields
                .into_iter()
                .find_map(|(number, value)| match value {
                    StoredValue::Text(text) if number == path_number => Some(text),
                    _ => None,
                })
                .expect("a stored :path")
        })
        .collect();
    for field in FIELDS {
        for term in segment.terms(&fields, field).expect("terms") {
            for posting in term.postings {
                if !segment.is_live(posting.document) {
                    continue;
                }
                let path = &paths[posting.document as usize];
                check(posting.document, path);
                assert_eq!(
                    posting.frequency as usize,
                    posting.positions.len(),
                    "{field} {path}: frequency"
                );
                let previous = postings
                    .entry(path.clone())
                    .or_default()
                    .insert((field.to_owned(), term.term.clone()), posting.positions);
                assert!(previous.is_none(), "{path} twice in {field}");
            }
        }
    }
}

/// The widths `segment_reader` decoded as `PACKED_SINGLE_BLOCK` on this
/// thread since the last call.
fn single_block_widths() -> BTreeSet<u8> {
    crate::index::lucene::segment_reader::SINGLE_BLOCK_WIDTHS
        .with(|widths| std::mem::take(&mut *widths.borrow_mut()))
}

/// Runs one session of `lines` over `memory`, as `replay_in` does.
fn session(memory: &mut Memory, lines: &[&str], scratch: &Path) {
    let calls: Vec<_> = lines
        .iter()
        .filter_map(|line| call_of(&line.split_whitespace().collect::<Vec<_>>()))
        .collect();
    let listing: Vec<String> = memory.files.keys().cloned().collect();
    let runs = RunLocation::new(scratch, "runs");
    let budget = SortBudget::of_bytes(1 << 20);
    let settings = WriterSettings {
        codec: SegmentCodec::Oak,
        merge_policy: MergePolicyChoice::Tiered,
        timestamps: vec![0; 16],
        near_real_time: false,
    };
    let outcome = run_session(
        SessionPlaces {
            files: &*memory,
            listing: &listing,
            scratch,
            runs: &runs,
            budget: &budget,
        },
        &calls,
        &settings,
    )
    .expect("session");
    for name in &outcome.removed {
        memory.files.remove(name);
    }
    for (name, path) in &outcome.written {
        memory
            .files
            .insert(name.clone(), std::fs::read(path).expect("written file"));
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    let scratch = std::env::temp_dir().join(format!(
        "froe-packed-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    scratch
}

/// The latest commit's segments, opened.
fn segments(memory: &Memory) -> Vec<SegmentFiles> {
    let listing: Vec<String> = memory.files.keys().cloned().collect();
    latest_commit(memory, &listing)
        .expect("commit")
        .map(|commit| commit.segments)
        .unwrap_or_default()
        .iter()
        .map(|entry| SegmentFiles::open(memory, entry).expect("segment"))
        .collect()
}

/// A segment froe's writer flushed with 1-, 2- and 4-bit
/// `PACKED_SINGLE_BLOCK` blocks in `.doc`, `.pos` and `.pay` reads back
/// through `segment_reader` with every document, frequency, position,
/// offset and payload its documents gave it.
#[test]
fn single_block_postings_read_back_as_written() {
    let text = script();
    let adds: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("add "))
        .take(600)
        .collect();
    let scratch = scratch("read");
    let mut memory = Memory::default();
    session(&mut memory, &adds, &scratch.join("1"));
    let expected: Postings = adds.iter().map(|line| expected_of(line)).collect();
    let segments = segments(&memory);
    assert_eq!(segments.len(), 1, "one flush");
    single_block_widths();
    let mut actual = Postings::new();
    read_postings(&segments[0], &mut actual, &|document, path| {
        assert_eq!(path, format!("/d/{document}"), "document order");
    });
    assert_eq!(
        single_block_widths(),
        BTreeSet::from([1, 2, 4]),
        "the segment holds 1-, 2- and 4-bit single-block blocks"
    );
    assert_eq!(actual, expected);
    let _ = std::fs::remove_dir_all(&scratch);
}

/// The pinned image's sessions over those postings, merged by
/// `TieredMergePolicy` and deleted across: froe leaves Lucene's bytes at
/// every close, the merged segment included.
#[test]
fn a_merge_over_single_block_postings_leaves_lucene_s_files() {
    replay_in(
        &fixtures().join("packed"),
        "packed",
        MergePolicyChoice::Tiered,
        true,
    );
}

/// The same sessions through froe alone: at every close the live
/// postings of the commit's segments — the merge's inputs before the
/// merging session, its output after — are exactly those of the live
/// documents the script added, and the inputs the merge read held
/// single-block blocks of 1, 2 and 4 bits.
#[test]
fn a_merge_keeps_the_live_postings_of_single_block_inputs() {
    let text = script();
    let scratch = scratch("merge");
    let mut memory = Memory::default();
    let mut live: Postings = BTreeMap::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut closes = 0;
    let mut merged = false;
    let mut widths = BTreeSet::new();
    for line in text.lines() {
        match line.split_whitespace().next() {
            Some("open") => lines.clear(),
            Some("close") => {
                closes += 1;
                let before = segments(&memory).len();
                if before > 0 {
                    // What the session's merge will read.
                    let mut inputs = Postings::new();
                    for segment in &segments(&memory) {
                        read_postings(segment, &mut inputs, &|_, _| {});
                    }
                    widths.extend(single_block_widths());
                    assert_eq!(inputs, live, "close {closes}: the inputs' live postings");
                }
                session(&mut memory, &lines, &scratch.join(closes.to_string()));
                for line in &lines {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    if words[0] == "add" {
                        let (path, terms) = expected_of(line);
                        live.insert(path, terms);
                    } else {
                        live.remove(words[1]);
                    }
                }
                let after = segments(&memory);
                merged |= after.len() < before + 1;
                let mut actual = Postings::new();
                for segment in &after {
                    read_postings(segment, &mut actual, &|_, _| {});
                }
                assert_eq!(actual, live, "close {closes}: live postings");
            }
            Some(_) => lines.push(line),
            None => {}
        }
    }
    assert!(merged, "TieredMergePolicy merged");
    assert!(
        widths.is_superset(&BTreeSet::from([1, 2, 4])),
        "the merge's inputs held 1-, 2- and 4-bit single-block blocks: {widths:?}"
    );
    let _ = std::fs::remove_dir_all(&scratch);
}
