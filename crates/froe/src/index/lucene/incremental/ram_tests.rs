//! The RAM a session's `IndexWriter` counts toward its flush, call by
//! call, against `IncProbe`'s `trace` of the pinned image: the flush
//! control's `activeBytes`, `getDeleteBytesUsed` and the writer's flush
//! count after every call, under compressed oops (the image's default)
//! and without them (`-XX:-UseCompressedOops`).

use std::path::Path;

use super::ram_flush::{FlushControl, QueuedDelete};
use super::tests::{Memory, document, fixtures};
use super::{
    MergePolicyChoice, ScratchDirectory, SessionOutcome, SessionPlaces, WriterCall, WriterSettings,
    run_session,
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

/// `IncProbe.generate(seed, from, count, body, width, binary, add)`.
pub(super) fn generate(seed: i64, (from, count): (i32, i32), shape: &Shape) -> Vec<String> {
    let &Shape {
        body,
        width,
        binary,
        add,
    } = shape;
    let mut random = Generator { state: seed };
    let mut lines = Vec::new();
    for j in from..from + count {
        let r = random.next();
        let path = if !add && j > from && r % 20 == 0 {
            format!("/d/{}", from + random.next() % (j - from))
        } else {
            format!("/d/{j}")
        };
        let mut line = vec![format!("{} {path}", if add { "add" } else { "upd" })];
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
        if binary > 0 {
            let length = random.next() % binary;
            let value: String = (0..length)
                .map(|v| char::from(b'a' + u8::try_from((j + v) % 26).expect("a letter")))
                .collect();
            line.push(format!("b:bin={value}"));
        }
        lines.push(line.join(" "));
        if !add && random.next() % 50 == 0 {
            lines.push(format!("del /d/{}", from + random.next() % (j - from + 1)));
        }
    }
    lines
}

/// What each generated document holds besides the fixed fields.
pub(super) struct Shape {
    /// Words in the body.
    pub(super) body: usize,
    /// With a width, the body's words are the document's own, padded.
    pub(super) width: usize,
    /// With a bound, a binary doc value of up to `binary - 1` bytes.
    pub(super) binary: i32,
    /// Whether each is an `addDocument` and no delete follows: a reindex.
    pub(super) add: bool,
}

/// `text` padded with `z` to `width` characters.
fn padded(text: &str, width: usize) -> String {
    let mut padded = text.to_owned();
    while padded.len() < width {
        padded.push('z');
    }
    padded
}

/// A probe script with its `gen`, `dels` and `big` lines expanded.
pub(super) fn expand(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let number = |at: usize, default: i64| {
            words
                .get(at)
                .map_or(default, |word| word.parse::<i64>().expect("a number"))
        };
        let size = |at: usize| usize::try_from(number(at, 0)).expect("a size");
        if words[0] == "gen" {
            let shape = Shape {
                body: usize::try_from(number(4, 60)).expect("a count"),
                width: size(5),
                binary: i32::try_from(number(6, 0)).expect("a bound"),
                add: words.get(7) == Some(&"add"),
            };
            let int = |at: usize| i32::try_from(number(at, 0)).expect("int");
            lines.extend(generate(number(1, 0), (int(2), int(3)), &shape));
        } else if words[0] == "dels" {
            for i in 0..size(2) {
                lines.push(format!(
                    "del {}",
                    padded(&format!("{}{i}", words[1]), size(3))
                ));
            }
        } else if words[0] == "big" {
            let body: Vec<String> = (0..size(2))
                .map(|i| padded(&format!("w{i}"), size(3)))
                .collect();
            lines.push(format!("upd {} t:body={}", words[1], body.join("_")));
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
            "upd" | "add" => {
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
                let term = (words[0] == "upd").then_some(words[1]);
                let pressure = control.document(term, kept, bytes);
                if kept {
                    active = bytes[at] + control.counts(at).0;
                }
                if pressure.flush[at] {
                    global = writer
                        .take()
                        .and_then(|done| done.global_fields().cloned())
                        .expect("a writer");
                    active = 0;
                    flushes += 1;
                    // `applyDeletesAndPurge` counts as a flush too.
                    if control.flushed()[at] {
                        control.applied_all();
                        flushes += 1;
                    }
                }
                if pressure.apply[at] {
                    control.applied_all();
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
                    if control.delete(delete).apply[at] {
                        control.applied_all();
                        flushes += 1;
                    }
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

/// Three thousand updates, each with a binary doc value of up to 2999
/// bytes besides every other kind: `BinaryDocValuesWriter`'s paged bytes,
/// lengths and documents-with-field bits, counted per call.
#[test]
fn binary_doc_values_count_as_lucene_counts_them() {
    compare("binary");
}

/// Fifteen thousand subtree deletes of thousand-character paths: the
/// global buffer passes 16 MiB at call 13467 with compressed oops and at
/// call 12888 without, and `onDelete` sets the apply-all flag there; the
/// big document after them flushes with the rest. A whole session refuses
/// at the first of the two calls.
#[test]
fn an_apply_all_the_reference_size_decides_is_counted_and_refused() {
    compare("applyall");
    let root = fixtures().join("ram").join("applyall");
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
    match session_over_nothing(&calls, "applyall") {
        Err(Error::IndexingStopped {
            rule: Some(rule),
            details,
            ..
        }) => {
            assert_eq!(rule, "R-lucene-ram-flush");
            assert!(details.contains("call 12888"), "{details}");
            assert!(details.contains("apply every buffered delete"), "{details}");
        }
        other => panic!("expected the refusal, got {other:?}"),
    }
}

/// Deletes of 1.2-million-character paths pass 16 MiB at the same call
/// under either reference size: every buffered delete is applied there
/// (`_0`'s deletions written at once), the document after them flushes on
/// its own slice's deletes, and a later flush finds the frozen packets
/// past 8 MiB and applies them all again. Files as Lucene writes them.
#[test]
fn a_session_applies_every_buffered_delete_where_lucene_does() {
    compare("applied");
    super::tests::replay_in(
        &fixtures().join("ram").join("applied"),
        "applied",
        MergePolicyChoice::Tiered,
        false,
    );
}

/// A reindex's writer: 120 `addDocument` calls of some 350 KiB of text
/// each, no delete term. Lucene flushes after documents 38, 76 and 114
/// under either reference size, and froe writes the same four segments.
#[test]
fn a_reindex_flushes_where_lucene_s_ram_buffer_fills() {
    compare("reindex");
    super::tests::replay_in(
        &fixtures().join("ram").join("reindex"),
        "reindex",
        MergePolicyChoice::Tiered,
        false,
    );
}

/// `calls` in one session over an empty directory.
fn session_over_nothing(calls: &[WriterCall], name: &str) -> crate::error::Result<SessionOutcome> {
    let scratch = std::env::temp_dir().join(format!(
        "froe-ram-{name}-session-{}-{:?}",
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
        calls,
        &settings,
    );
    let _ = std::fs::remove_dir_all(&scratch);
    outcome
}

/// **R-merge-scheduling**, a flush before `close`: one-document sessions
/// leave small segments; a session whose RAM buffer fills mid-session
/// flushes one more, after which the tiered policy finds a merge — which
/// Oak's `ConcurrentMergeScheduler` runs beside the writer's own thread.
#[test]
fn a_merge_found_after_a_flush_before_close_is_refused() {
    const SMALL_SESSIONS: usize = 9;
    // `IncProbe.generate`'s documents: small ones, then the `flushes`
    // fixture's first session, which fills the buffer before `close`.
    let calls = |script: &str| -> Vec<WriterCall> {
        expand(script)
            .iter()
            .filter_map(|line| {
                let words: Vec<&str> = line.split_whitespace().collect();
                super::tests::call_of(&words)
            })
            .collect()
    };
    let scratch = std::env::temp_dir().join(format!(
        "froe-ram-merge-after-flush-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    let settings = WriterSettings {
        codec: SegmentCodec::Oak,
        merge_policy: MergePolicyChoice::Tiered,
        timestamps: Vec::new(),
        near_real_time: false,
    };
    let mut memory = Memory::default();
    let session = |memory: &mut Memory, calls: &[WriterCall], at: usize| {
        let listing: Vec<String> = memory.files.keys().cloned().collect();
        let session_scratch = scratch.join(at.to_string());
        let runs = RunLocation::new(&session_scratch, "runs");
        let budget = SortBudget::of_bytes(1 << 26);
        let outcome = run_session(
            SessionPlaces {
                files: &*memory,
                listing: &listing,
                scratch: &session_scratch,
                runs: &runs,
                budget: &budget,
            },
            calls,
            &settings,
        )?;
        for name in &outcome.removed {
            memory.files.remove(name);
        }
        for (name, path) in &outcome.written {
            memory
                .files
                .insert(name.clone(), std::fs::read(path).expect("written file"));
        }
        crate::error::Result::Ok(outcome)
    };
    for at in 0..SMALL_SESSIONS {
        let small = calls(&format!("gen 21 {} 1 10 5", 1000 + at));
        session(&mut memory, &small, at).expect("a one-document session");
    }
    let outcome = session(&mut memory, &calls("gen 21 0 100 1400 250"), SMALL_SESSIONS);
    let _ = std::fs::remove_dir_all(&scratch);
    match outcome {
        Err(Error::IndexingStopped {
            rule: Some(rule),
            details,
            ..
        }) => {
            assert_eq!(rule, "R-merge-scheduling");
            assert!(
                details.contains("found a merge after that flush"),
                "{details}"
            );
        }
        other => panic!("expected the refusal, got {other:?}"),
    }
}
