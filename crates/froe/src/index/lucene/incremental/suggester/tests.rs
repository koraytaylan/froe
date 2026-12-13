//! The suggester against `SugProbe.java`'s run of oak-lucene 1.90.0's
//! own `DefaultIndexWriter` in the pinned image
//! (`tests/fixtures/lucene-incremental/suggest`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::*;
use crate::error::Error;
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
use crate::index::lucene::incremental::{
    MergePolicyChoice, SessionPlaces, WriterCall, WriterSettings, run_session,
};

/// A directory read from a probe's dump.
struct Dumped {
    files: BTreeMap<String, Vec<u8>>,
}

impl Dumped {
    fn read(path: &Path) -> Self {
        let mut files = BTreeMap::new();
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries {
                let entry = entry.unwrap();
                files.insert(
                    entry.file_name().to_string_lossy().into_owned(),
                    std::fs::read(entry.path()).unwrap(),
                );
            }
        }
        Self { files }
    }

    fn listing(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }
}

impl IndexFiles for Dumped {
    fn read_file(&self, name: &str) -> Result<Vec<u8>> {
        self.files
            .get(name)
            .cloned()
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("no file {name}"),
            })
    }
}

fn probe(close: usize) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lucene-incremental/suggest/sugout/s1")
        .join(close.to_string())
}

/// The `timestamp` diagnostic of a `.si`.
fn timestamp(si: &[u8]) -> i64 {
    let key = b"\x09timestamp";
    let at = si
        .windows(key.len())
        .position(|window| window == key)
        .expect("a timestamp")
        + key.len();
    let length = usize::from(si[at]);
    std::str::from_utf8(&si[at + 1..at + 1 + length])
        .unwrap()
        .parse()
        .unwrap()
}

/// Builds the suggester over close `data`'s index, from close `before`'s
/// suggest directory, and compares it with close `after`'s.
fn assert_build(data: usize, before: Option<usize>, after: usize) {
    let index = Dumped::read(&probe(data).join("data"));
    let commit = latest_commit(&index, &index.listing()).unwrap().unwrap();
    let terms = suggest_terms(&index, &commit.segments)
        .unwrap()
        .expect("terms");
    let previous = before.map_or_else(
        || Dumped {
            files: BTreeMap::new(),
        },
        |close| Dumped::read(&probe(close).join("suggest-data")),
    );
    let expected = Dumped::read(&probe(after).join("suggest-data"));
    let si = expected
        .files
        .iter()
        .find(|(name, _)| Path::new(name).extension().is_some_and(|e| e == "si"))
        .map(|(_, bytes)| bytes.clone())
        .unwrap();
    let scratch = std::env::temp_dir().join(format!(
        "froe-suggester-{}-{data}-{after}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    let runs = RunLocation::new(&scratch, "runs");
    let analyzer = Analyzer::new(AnalyzerSettings::default());
    let analyze = |text: &str| -> Analyzed { analyzed_text(&analyzer.tokens("text", text)) };
    let listing = previous.listing();
    let build = build_suggester(
        &SuggestPlaces {
            files: &previous,
            listing: &listing,
            scratch: &scratch.join("suggest"),
            runs: &runs,
            budget: &SortBudget::of_bytes(1 << 20),
        },
        &terms,
        &analyze,
        timestamp(&si),
    )
    .unwrap();
    let SuggestBuild::Written {
        written, removed, ..
    } = build
    else {
        panic!("the build failed");
    };
    let mut after_files: BTreeMap<String, Vec<u8>> = previous.files.clone();
    for name in &removed {
        after_files.remove(name);
    }
    for (name, path) in &written {
        after_files.insert(name.clone(), std::fs::read(path).unwrap());
    }
    let _ = std::fs::remove_dir_all(&scratch);
    let names = |files: &BTreeMap<String, Vec<u8>>| files.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&after_files), names(&expected.files), "close {after}");
    for (name, bytes) in &expected.files {
        assert!(after_files[name] == *bytes, "close {after}: {name} differs");
    }
}

#[test]
fn the_first_build_is_lucene_s_bytes() {
    assert_build(1, None, 1);
}

#[test]
fn a_rebuild_replaces_the_previous_one_as_lucene_does() {
    // Close 3 rebuilt over close 2's suggest directory (close 1's build).
    assert_build(3, Some(2), 3);
    // Close 5: the reindex, over a suggest directory it removed.
    assert_build(5, None, 5);
}

#[test]
fn edge_grams_take_up_to_three_code_points() {
    let token = |text: &str| Token {
        bytes: text.as_bytes().to_vec(),
        position_increment: 1,
        start_offset: 0,
        end_offset: i32::try_from(text.len()).unwrap(),
        payload: None,
    };
    let grams = edge_grams(&[token("hello"), token("a"), token("é€x")]);
    let texts: Vec<String> = grams
        .iter()
        .map(|gram| String::from_utf8(gram.bytes.clone()).unwrap())
        .collect();
    assert_eq!(texts, ["h", "he", "hel", "a", "é", "é€", "é€x"]);
    let increments: Vec<i32> = grams.iter().map(|gram| gram.position_increment).collect();
    assert_eq!(increments, [1, 0, 0, 1, 1, 0, 0]);
}

#[test]
fn an_empty_token_gives_no_gram_and_passes_its_increment_on() {
    // Lucene 4.7.2 `EdgeNGramTokenFilter.incrementToken`: `curGramSize`
    // (1) > `curCodePointCount` (0) emits nothing for an empty token, and
    // `savePosIncr += posIncr` hands its increment to the next first gram.
    let token = |text: &str, increment: i32| Token {
        bytes: text.as_bytes().to_vec(),
        position_increment: increment,
        start_offset: 0,
        end_offset: i32::try_from(text.len()).unwrap(),
        payload: None,
    };
    let grams = edge_grams(&[token("", 1), token("ab", 2), token("", 1)]);
    let texts: Vec<String> = grams
        .iter()
        .map(|gram| String::from_utf8(gram.bytes.clone()).unwrap())
        .collect();
    assert_eq!(texts, ["a", "ab"]);
    let increments: Vec<i32> = grams.iter().map(|gram| gram.position_increment).collect();
    assert_eq!(increments, [3, 0]);
    assert_eq!(edge_grams(&[token("", 1)]), Vec::new());
}

/// `FieldFactory.newPathField` and `newSuggestField`, as `SugProbe` adds
/// them.
fn probe_document(path: &str, words: Option<&str>) -> Document {
    let mut path_field = Field::indexed(
        ":path",
        IndexOptions::Documents,
        vec![Token {
            bytes: path.as_bytes().to_vec(),
            position_increment: 1,
            start_offset: 0,
            end_offset: i32::try_from(path.len()).unwrap(),
            payload: None,
        }],
    );
    path_field.omit_norms = true;
    path_field.stored = Some(crate::index::lucene::writer::StoredValue::Text(
        path.to_owned(),
    ));
    let mut fields = vec![path_field];
    if let Some(words) = words {
        let analyzer = Analyzer::new(AnalyzerSettings::default());
        let tokens =
            analyzed_text(&analyzer.tokens(SUGGEST_FIELD, &words.replace('_', " "))).unwrap();
        let mut suggest = Field::indexed(
            SUGGEST_FIELD,
            IndexOptions::DocumentsAndFrequenciesAndPositions,
            tokens,
        );
        suggest.omit_norms = true;
        fields.push(suggest);
    }
    Document { fields }
}

/// The `timestamp` and `source` of every `.si` in `files`, by segment.
fn descriptors(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, (bool, i64)> {
    files
        .iter()
        .filter_map(|(name, bytes)| {
            let segment = name.strip_suffix(".si")?;
            let merged = bytes.windows(5).any(|window| window == b"merge");
            Some((segment.to_owned(), (merged, timestamp(bytes))))
        })
        .collect()
}

/// Replays a `SugProbe` script: each close's session over the index
/// froe left, near-real-time where Oak's writer updated the suggester,
/// must leave Lucene's files, and each suggester build Lucene's bytes.
#[allow(
    clippy::too_many_lines,
    reason = "one replay of a probe script, read top to bottom"
)]
/// The probes ran Oak's writer with `SerialMergeScheduler`
/// (`DefaultDirectoryFactory` without a copier): the schedule froe writes,
/// the merge thread running ahead of Oak's (`merge`'s "merge thread's
/// schedule").
fn replay(script: &str) {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lucene-incremental/suggest");
    let text = std::fs::read_to_string(root.join("sugscripts").join(script)).unwrap();
    let out = root.join("sugout").join(script);
    let scratch = std::env::temp_dir().join(format!(
        "froe-suggest-replay-{script}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    let mut data: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut suggest: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut last_updated: Option<String> = None;
    let mut calls: Vec<WriterCall> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut closes = 0;
    let mut policy = MergePolicyChoice::Tiered;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[0] {
            "open" => {
                calls.clear();
                policy = MergePolicyChoice::from_definition(words.get(2).copied());
                if words[1] == "reindex" {
                    data.clear();
                    suggest.clear();
                    last_updated = None;
                    seen.clear();
                }
            }
            "upd" => calls.push(WriterCall::Update {
                path: words[1].to_owned(),
                document: probe_document(words[1], words.get(2).copied()),
            }),
            "del" => calls.push(WriterCall::DeleteSubtree {
                path: words[1].to_owned(),
            }),
            "close" => {
                closes += 1;
                let close = out.join(closes.to_string());
                let state = std::fs::read_to_string(close.join("STATE.txt")).unwrap();
                let updated_at = state
                    .lines()
                    .skip_while(|line| !line.starts_with(":suggest-data"))
                    .find_map(|line| line.trim().strip_prefix("@lastUpdated="))
                    .map(str::to_owned);
                let near_real_time = updated_at != last_updated;
                last_updated = updated_at;
                let expected = Dumped::read(&close.join("data"));
                let fresh: Vec<(bool, i64)> = descriptors(&expected.files)
                    .into_iter()
                    .filter(|(name, _)| !seen.contains(name))
                    .map(|(_, descriptor)| descriptor)
                    .collect();
                let flushed: Vec<i64> = fresh
                    .iter()
                    .filter(|(merged, _)| !merged)
                    .map(|(_, at)| *at)
                    .collect();
                let merged: Vec<i64> = fresh
                    .iter()
                    .filter(|(merged, _)| *merged)
                    .map(|(_, at)| *at)
                    .collect();
                seen.extend(descriptors(&expected.files).into_keys());
                let mut timestamps = vec![flushed.first().or(merged.first()).copied().unwrap_or(0)];
                timestamps.extend(merged);
                let settings = WriterSettings {
                    codec: SegmentCodec::Oak,
                    merge_policy: policy,
                    timestamps,
                    near_real_time,
                };
                let session_scratch = scratch.join(format!("data{closes}"));
                let runs = RunLocation::new(&session_scratch, "runs");
                let budget = SortBudget::of_bytes(1 << 20);
                let current = Dumped {
                    files: data.clone(),
                };
                let listing = current.listing();
                let outcome = run_session(
                    SessionPlaces {
                        files: &current,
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
                    data.remove(name);
                }
                for (name, path) in &outcome.written {
                    data.insert(name.clone(), std::fs::read(path).unwrap());
                }
                let lengths = |files: &BTreeMap<String, Vec<u8>>| {
                    files
                        .iter()
                        .map(|(name, bytes)| (name.clone(), bytes.len()))
                        .collect::<Vec<_>>()
                };
                assert_eq!(
                    lengths(&data),
                    lengths(&expected.files),
                    "{script} close {closes}: :data"
                );
                for (name, bytes) in &data {
                    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
                    if name.starts_with("segments")
                        || matches!(extension, Some("del" | "si" | "cfs" | "cfe"))
                    {
                        assert!(
                            *bytes == expected.files[name],
                            "{script} close {closes}: {name} differs"
                        );
                    }
                }
                if !near_real_time {
                    continue;
                }
                let terms = outcome.suggest_terms.expect("suggest terms");
                let expected_suggest = Dumped::read(&close.join("suggest-data"));
                let si = expected_suggest
                    .files
                    .iter()
                    .find(|(name, _)| Path::new(name).extension().is_some_and(|e| e == "si"))
                    .map(|(_, bytes)| timestamp(bytes))
                    .unwrap();
                let previous = Dumped {
                    files: suggest.clone(),
                };
                let listing = previous.listing();
                let analyzer = Analyzer::new(AnalyzerSettings::default());
                let analyze =
                    |text: &str| -> Analyzed { analyzed_text(&analyzer.tokens("text", text)) };
                let build = build_suggester(
                    &SuggestPlaces {
                        files: &previous,
                        listing: &listing,
                        scratch: &scratch.join(format!("suggest{closes}")),
                        runs: &runs,
                        budget: &budget,
                    },
                    &terms,
                    &analyze,
                    si,
                )
                .unwrap();
                let SuggestBuild::Written {
                    written, removed, ..
                } = build
                else {
                    panic!("{script} close {closes}: the build failed");
                };
                for name in &removed {
                    suggest.remove(name);
                }
                for (name, path) in &written {
                    suggest.insert(name.clone(), std::fs::read(path).unwrap());
                }
                assert!(
                    suggest == expected_suggest.files,
                    "{script} close {closes}: :suggest-data differs"
                );
            }
            other => panic!("probe command {other}"),
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}

/// Updates and a delete with the suggester rebuilt, a commit inside the
/// update interval, one with nothing to write, and a reindex.
#[test]
fn oak_s_writer_sessions_with_the_suggester_leave_lucene_s_files() {
    replay("s1");
}

/// Ten segments merged in a commit that also deletes from the oldest: the
/// near-real-time reader has the merge chosen before the delete applies.
#[test]
fn a_merge_chosen_by_the_near_real_time_reader_precedes_the_deletes() {
    // The merge's `_mergeInit` applied the deletes, which reach no other
    // segment: had the writer's `close` applied them first, it would have
    // checkpointed once in its place and the merge read the same live
    // documents — the bytes are the same either way (the `race` probe's
    // `pairmerge` scenario, forced both ways in the pinned image).
    replay("s2");
}

/// The same with the oldest segment emptied: with the merge thread ahead,
/// Lucene drops it at `_mergeInit` and merges the other nine — what the
/// image wrote. Had `close` applied the deletes first, the empty segment
/// would have stayed in the merge (`mergeFactor` 10): the `race` probe's
/// `both` scenario, `delay=3000`.
#[test]
fn a_segment_the_merge_empties_is_dropped_from_it() {
    replay("s3");
}

/// Ten small segments written under `NoMergePolicy`, then a commit that
/// deletes every document of them: the reader's `TieredMergePolicy`
/// chooses the ten before the deletes apply, `_mergeInit` drops all ten,
/// and the merge writes nothing — though it took a segment name.
#[test]
fn a_merge_whose_segments_the_deletes_all_empty_writes_nothing() {
    replay("s4");
}

/// Eleven segments written under `NoMergePolicy`, the first far larger;
/// the reader's `TieredMergePolicy` merges ten, and the commit deletes
/// from one of them and from the large one it left out. With the merge
/// thread ahead, its `_mergeInit` and the writer's `close` checkpoint
/// once each — what the image wrote, and the `race` probe's `pairboth`
/// scenario at `delay=0`; `close` first checkpoints once, its
/// `segments_N` version one lower (`delay=3000`).
#[test]
fn deletes_reaching_the_merge_and_the_rest_follow_the_merge_thread() {
    replay("s6");
}

/// The same with the delete reaching only the large segment: `close`
/// alone applies it, whichever thread runs first.
#[test]
fn deletes_reaching_only_the_rest_are_close_s() {
    replay("s7");
}

/// Twenty-two segments, twenty-one written under `NoMergePolicy`: one
/// near-real-time reader's `findMerges` chooses two merges of ten, run in
/// turn.
#[test]
fn one_reader_runs_two_merges_in_turn() {
    // No delete reaches a merging segment: either scheduler writes this.
    replay("s5");
}

/// Nineteen one-document segments, eighteen written under
/// `NoMergePolicy`: the reader's `findMerges` chooses one merge of ten
/// (nine left, too few for another), and once it commits the policy finds
/// the merged segment and the nine: the merge thread, running ahead, runs
/// that merge too (`_j`, then `_k`, one segment left — the image's
/// bytes). Had `close` set `closing` before the first merge finished, the
/// second would never have run.
#[test]
fn a_merge_the_last_one_s_completion_finds_runs_ahead_of_close() {
    replay("s8");
}
