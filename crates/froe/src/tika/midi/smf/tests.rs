//! The SMF reader against `SoundProbe.java`'s results from the pinned
//! image (spec-java-sound.md §4.2), plus black-box expectations.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::fmt::Write as _;

use super::{Division, Message, Sequence, Skip, SmfError, read_counted};
use crate::clean_room::{self, Case, Outcome, VectorFile};

const DIRECTORY: &str = "wp17-sound";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The probe's description of a sequence.
fn describe(sequence: &Sequence) -> String {
    let division = match sequence.division {
        Division::Ppq => "PPQ",
        Division::Smpte24 => "SMPTE_24",
        Division::Smpte25 => "SMPTE_25",
        Division::Smpte30Drop => "SMPTE_30DROP",
        Division::Smpte30 => "SMPTE_30",
    };
    let tracks: Vec<String> = sequence
        .tracks
        .iter()
        .map(|track| {
            let mut events: Vec<String> = track
                .events
                .iter()
                .map(|event| {
                    let message = match &event.message {
                        Message::Meta(kind, data) => format!("M{kind:02x}.{}", hex(data)),
                        Message::SysEx(status, data) => format!("S{status:02x}.{}", hex(data)),
                        Message::Channel(bytes) => format!("C{}", hex(bytes)),
                    };
                    format!("{}:{message}", event.tick)
                })
                .collect();
            events.push(format!("{}:M2f.", track.end));
            events.join(" ")
        })
        .collect();
    format!("d={division};t={}", tracks.join("|"))
}

/// A `midi/...` case: the probe's result, or Java's own where the outcome
/// depends on the JVM's heap (froe refuses those).
fn midi_case(case: &Case, refused: &mut usize) -> Outcome {
    let data = case.input_bytes().expect("hex input");
    let skip = if case.identifier.ends_with("/fully") {
        Skip::Fully
    } else {
        Skip::Tika
    };
    let (outcome, position, past) = read_counted(&data, skip);
    let described = match outcome {
        Ok(sequence) => describe(&sequence),
        Err(SmfError::Invalid) => "x=javax.sound.midi.InvalidMidiDataException".to_owned(),
        Err(SmfError::Eof) => "x=java.io.EOFException".to_owned(),
        Err(SmfError::Failed(reason)) => {
            let class = reason.split(':').next().unwrap_or_default();
            format!("x=java.lang.{class}")
        }
        Err(SmfError::HeapDependent(_)) => {
            *refused += 1;
            return case.expected.clone();
        }
    };
    Outcome::returned(&format!("p={position},{};{described}", u8::from(past)))
}

fn check(file: &VectorFile) -> usize {
    let mut refused = 0;
    file.compare(|case| midi_case(case, &mut refused))
        .assert_conforms();
    refused
}

#[test]
fn hand_picked_sweeps_and_truncations_match_the_image() {
    let refused = check(&clean_room::load(&format!("{DIRECTORY}/midi.tsv.gz")));
    assert_eq!(refused, 12, "the over-long track cases froe refuses");
}

#[test]
fn seeded_fuzz_matches_the_image() {
    check(&clean_room::load(&format!(
        "{DIRECTORY}/midi-fuzz-seed-20261210.tsv.gz"
    )));
}

#[test]
fn heap_dependent_lengths_are_refused() {
    let file = clean_room::load(&format!("{DIRECTORY}/midi-heap.tsv.gz"));
    for case in &file.cases {
        let data = case.input_bytes().expect("hex input");
        let (outcome, _, _) = read_counted(&data, Skip::Tika);
        let refused = matches!(outcome, Err(SmfError::HeapDependent(_)));
        // Every length in the sweep is over 64 MiB but the first, which
        // is exactly 64 MiB and still modelled.
        assert_eq!(
            refused,
            !case.identifier.contains("/67108864/"),
            "{}",
            case.identifier
        );
    }
}

/// Checks every `*.tsv.gz` in `FROE_WP17_FUZZ_DIRECTORY` whose name starts
/// with `midi` (the full local parity corpus, process.md §4.5, not
/// committed).
#[test]
#[ignore = "runs the uncommitted 10^6-case corpus; set FROE_WP17_FUZZ_DIRECTORY"]
fn full_parity_corpus_matches_the_image() {
    let directory =
        std::env::var("FROE_WP17_FUZZ_DIRECTORY").expect("set FROE_WP17_FUZZ_DIRECTORY");
    let mut files: Vec<_> = std::fs::read_dir(&directory)
        .expect("read the corpus directory")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| {
            let name = path.file_name().expect("a name").to_string_lossy();
            name.starts_with("midi") && name.ends_with(".tsv.gz")
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no MIDI corpus files in {directory}");
    let (mut cases, mut refused) = (0, 0);
    for path in files {
        let file = clean_room::load(path.to_str().expect("a UTF-8 path"));
        cases += file.cases.len();
        refused += check(&file);
    }
    eprintln!("{cases} cases conform ({refused} refused as heap-dependent)");
}

#[test]
fn events_keep_tick_order() {
    // Deltas 10, then a wrap back to 5, then 0: the later events at tick 5
    // go before the first, in arrival order; the end follows the latest.
    let body = [
        0x0A, 0xFF, 0x01, 0x01, b'a', //
        0x81, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7B, 0xFF, 0x01, 0x01, b'b', //
        0x00, 0xFF, 0x01, 0x01, b'c',
    ];
    let mut file = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk".to_vec();
    file.extend_from_slice(&u32::try_from(body.len()).expect("small").to_be_bytes());
    file.extend_from_slice(&body);
    let (sequence, consumed, past) = super::read(&file, Skip::Tika).expect("a sequence");
    assert_eq!((consumed, past), (file.len(), false));
    let track = &sequence.tracks[0];
    let order: Vec<(i64, u8)> = track
        .events
        .iter()
        .map(|event| match &event.message {
            Message::Meta(_, data) => (event.tick, data[0]),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(order, [(5, b'b'), (5, b'c'), (10, b'a')]);
    assert_eq!(track.end, 10);
}
