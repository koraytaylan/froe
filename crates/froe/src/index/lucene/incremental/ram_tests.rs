//! The RAM a session's `IndexWriter` counts toward its flush, call by
//! call, against `IncProbe`'s `trace` of the pinned image: the flush
//! control's `activeBytes`, `getDeleteBytesUsed` and the writer's flush
//! count after every call, under compressed oops (the image's default)
//! and without them (`-XX:-UseCompressedOops`).

use std::path::Path;

use super::ram_flush::{FlushControl, QueuedDelete};
use super::tests::{Memory, document, fixtures};
use super::{
    MergePolicyChoice, ScratchDirectory, SessionPlaces, WriterCall, WriterSettings, run_session,
};
use crate::error::Error;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::writer::{GlobalFieldNumbers, LuceneIndexWriter, SegmentCodec};

/// `IncProbe.generate`'s 64-bit linear congruential generator.
struct Generator {
    state: i64,
}

impl Generator {
    fn next(&mut self) -> i32 {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.state as u64) >> 33) as i32
    }

    fn word(k: i32) -> String {
        format!("v{}", base36(k))
    }

    fn words(&mut self, count: usize, range: i32, separator: &str) -> String {
        (0..count)
            .map(|_| Self::word(self.next() % range))
            .collect::<Vec<_>>()
            .join(separator)
    }
}

/// `Integer.toString(k, 36)` of a non-negative `k`.
fn base36(k: i32) -> String {
    let mut digits = Vec::new();
    let mut rest = k;
    loop {
        digits.push(std::char::from_digit((rest % 36).unsigned_abs(), 36).expect("digit"));
        rest /= 36;
        if rest == 0 {
            break;
        }
    }
    digits.into_iter().rev().collect()
}

/// `IncProbe.generate(seed, from, count, body, width)`.
pub(super) fn generate(seed: i64, from: i32, count: i32, body: usize, width: usize) -> Vec<String> {
    let mut random = Generator { state: seed };
    let mut lines = Vec::new();
    for j in from..from + count {
        let r = random.next();
        let path = if j > from && r % 20 == 0 {
            format!("/d/{}", from + random.next() % (j - from))
        } else {
            format!("/d/{j}")
        };
        let mut line = vec![format!("upd {path}")];
        if width > 0 {
            let own: Vec<String> = (0..body)
                .map(|i| format!("{:z<width$}", format!("u{}x{i}", base36(j))))
                .collect();
            line.push(format!("t:body={}", own.join("_")));
        } else {
            line.push(format!("t:body={}", random.words(body, 30000, "_")));
        }
        line.push(format!("o:full={}", random.words(20, 2000, "_")));
        line.push(format!("s:type=type{}", random.next() % 13));
        line.push(format!("f:tags={}", random.words(4, 500, "_")));
        line.push(format!("n:num={}", i64::from(random.next()) - (1 << 30)));
        line.push(format!("d:sort=k{}", random.next() % 5000));
        if random.next() % 3 == 0 {
            let values = 1 + random.next() % 4;
            let all: Vec<String> = (0..values)
                .map(|_| format!("m{}", random.next() % 50))
                .collect();
            line.push(format!("ss:multi={}", all.join(",")));
        }
        if random.next() % 7 == 0 {
            let all: Vec<String> = (0..3)
                .map(|_| {
                    let word = Generator::word(random.next() % 300);
                    format!("{word}|x{}", random.next() % 9)
                })
                .collect();
            line.push(format!("p:pay={}", all.join("_")));
        }
        lines.push(line.join(" "));
        if random.next() % 50 == 0 {
            lines.push(format!("del /d/{}", from + random.next() % (j - from + 1)));
        }
    }
    lines
}

/// A probe script with its `gen` lines expanded.
pub(super) fn expand(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words[0] == "gen" {
            let number = |at: usize| words[at].parse::<i64>().expect("a number");
            let body = words
                .get(4)
                .map_or(60, |words| words.parse().expect("a count"));
            let width = words
                .get(5)
                .map_or(0, |words| words.parse().expect("a width"));
            lines.extend(generate(
                number(1),
                i32::try_from(number(2)).expect("int"),
                i32::try_from(number(3)).expect("int"),
                body,
                width,
            ));
        } else {
            lines.push(line.to_owned());
        }
    }
    lines
}

/// One traced call: `(call, activeBytes, deleteBytes, flushes)`.
type Reading = (usize, i64, i64, usize);

/// Replays `lines`, flushing as reference size `at` decides, and returns
/// each session's readings.
fn trace(lines: &[String], at: usize, scratch: &Path) -> Vec<Vec<Reading>> {
    let runs = RunLocation::new(scratch, "runs");
    let budget = SortBudget::of_bytes(1 << 26);
    let mut global = GlobalFieldNumbers::new();
    let mut sessions = Vec::new();
    let mut readings = Vec::new();
    let mut control = FlushControl::default();
    let mut writer: Option<LuceneIndexWriter<ScratchDirectory>> = None;
    let mut active = 0;
    let mut flushes = 0;
    let mut call = 0;
    let mut segment = 0;
    for line in lines {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[0] {
            "open" | "trace" => {}
            "upd" => {
                call += 1;
                let current = writer.get_or_insert_with(|| {
                    segment += 1;
                    let directory =
                        ScratchDirectory::new(&scratch.join(segment.to_string())).expect("scratch");
                    LuceneIndexWriter::new(directory, runs.clone(), budget.clone())
                        .with_codec(SegmentCodec::Oak)
                        .into_index("_0", global.clone())
                        .with_ram_accounting()
                });
                let before = current.dropped_documents();
                current.add_document(&document(&words)).expect("a document");
                let kept = current.dropped_documents() == before;
                let bytes = [
                    current.ram_bytes_used(0).expect("counted"),
                    current.ram_bytes_used(1).expect("counted"),
                ];
                let pressure = control.document(words[1], kept, bytes);
                assert_eq!(
                    pressure.apply, [false; 2],
                    "call {call}: no apply-all expected"
                );
                if kept {
                    active = bytes[at] + control.counts(at).0;
                }
                if pressure.flush[at] {
                    global = writer
                        .take()
                        .and_then(|done| done.global_fields().cloned())
                        .expect("a writer");
                    let apply = control.flushed();
                    assert_eq!(apply, [false; 2], "call {call}: no apply-all expected");
                    active = 0;
                    flushes += 1;
                }
                readings.push((call, active, control.counts(at).1, flushes));
            }
            "del" => {
                call += 1;
                for delete in [
                    QueuedDelete::Term(words[1].as_bytes().to_vec()),
                    QueuedDelete::Prefix(format!("{}/", words[1]).into_bytes()),
                ] {
                    let pressure = control.delete(delete);
                    assert_eq!(
                        pressure.apply, [false; 2],
                        "call {call}: no apply-all expected"
                    );
                }
                readings.push((call, active, control.counts(at).1, flushes));
            }
            "close" => {
                if let Some(done) = writer.take() {
                    global = done.global_fields().cloned().expect("global");
                }
                control = FlushControl::default();
                sessions.push(std::mem::take(&mut readings));
                active = 0;
                flushes = 0;
                call = 0;
            }
            other => panic!("probe command {other}"),
        }
    }
    sessions
}

/// The sampled readings `TRACE-<session>-<reference>.txt` holds.
fn expected(root: &Path, session: usize, reference: i64) -> Vec<Reading> {
    let text = std::fs::read_to_string(root.join(format!("TRACE-{session}-{reference}.txt")))
        .expect("trace");
    text.lines()
        .map(|line| {
            let numbers: Vec<i64> = line
                .split_whitespace()
                .map(|word| word.parse().expect("a number"))
                .collect();
            (
                usize::try_from(numbers[0]).expect("call"),
                numbers[1],
                numbers[2],
                usize::try_from(numbers[3]).expect("flushes"),
            )
        })
        .collect()
}

fn compare(script: &str) {
    let root = fixtures().join("ram").join(script);
    let lines = expand(&std::fs::read_to_string(root.join("script")).expect("script"));
    for (at, reference) in [4i64, 8].into_iter().enumerate() {
        let scratch = std::env::temp_dir().join(format!(
            "froe-ram-{script}-{reference}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        let sessions = trace(&lines, at, &scratch);
        let _ = std::fs::remove_dir_all(&scratch);
        for (session, readings) in sessions.iter().enumerate() {
            for want in expected(&root, session + 1, reference) {
                let got = readings[want.0 - 1];
                assert_eq!(
                    got,
                    want,
                    "{script} session {} with {reference}-byte references",
                    session + 1
                );
            }
        }
    }
}

/// Twenty-six thousand updates (one throwing on a doc-values type
/// change) with deletes between them, then twenty-two thousand more over
/// the index: every field kind Oak writes, offsets, frequencies-only
/// postings, payloads, sorted-set values. Each session crosses the
/// buffer once — at a different call under each reference size.
#[test]
fn the_writer_counts_its_ram_as_lucene_does() {
    compare("mixed");
}

/// The first session of `mixed` through a whole writer session: the image
/// flushes after call 18917 with compressed oops and after call 17452
/// without, so the session refuses at the first of them.
#[test]
fn a_flush_the_reference_size_decides_is_refused() {
    let root = fixtures().join("ram").join("mixed");
    let lines = expand(&std::fs::read_to_string(root.join("script")).expect("script"));
    let calls: Vec<WriterCall> = lines
        .iter()
        .skip_while(|line| *line != "trace")
        .take_while(|line| *line != "close")
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words[0] {
                "upd" => Some(WriterCall::Update {
                    path: words[1].to_owned(),
                    document: document(&words),
                }),
                "del" => Some(WriterCall::DeleteSubtree {
                    path: words[1].to_owned(),
                }),
                _ => None,
            }
        })
        .collect();
    let scratch = std::env::temp_dir().join(format!(
        "froe-ram-refusal-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    let memory = Memory::default();
    let runs = RunLocation::new(&scratch, "runs");
    let budget = SortBudget::of_bytes(1 << 26);
    let settings = WriterSettings {
        codec: SegmentCodec::Oak,
        merge_policy: MergePolicyChoice::Tiered,
        timestamps: Vec::new(),
        near_real_time: false,
    };
    let outcome = run_session(
        SessionPlaces {
            files: &memory,
            listing: &[],
            scratch: &scratch,
            runs: &runs,
            budget: &budget,
        },
        &calls,
        &settings,
    );
    let _ = std::fs::remove_dir_all(&scratch);
    match outcome {
        Err(Error::IndexingStopped {
            rule: Some(rule),
            details,
            ..
        }) => {
            assert_eq!(rule, "R-lucene-ram-flush");
            assert!(details.contains("call 17452"), "{details}");
        }
        other => panic!("expected the refusal, got {other:?}"),
    }
}

/// Two sessions of few, large documents, each crossing the buffer more
/// than once at the same calls under either reference size: the flushed
/// segments, their deletions (older generations' through the global
/// packets, each one's own prefix deletes through its private packet) and
/// the commits are Lucene's. The `.cfs` files are compared by length.
#[test]
fn a_session_flushes_where_lucene_s_ram_buffer_fills() {
    compare("flushes");
    super::tests::replay_in(
        &fixtures().join("ram").join("flushes"),
        "flushes",
        MergePolicyChoice::Tiered,
        false,
    );
}
