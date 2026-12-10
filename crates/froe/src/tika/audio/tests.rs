//! The `AudioSystem.getAudioFileFormat` reader chain against
//! `SoundProbe.java`'s results from the pinned image (spec-java-sound.md
//! §4.3), plus the 80-bit extended conversion's edge values.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::aiff::extended;
use super::audio_file_format;
use crate::clean_room::{self, Case, Outcome, VectorFile};
use crate::tika::ExtractionError;
use crate::tika::sink::Halt;

const DIRECTORY: &str = "wp17-sound";

/// An `audio/...` or `fuzz/...` case: the probe's description of what the
/// chain answers, or Java's own where froe refuses (a heap-dependent MIDI
/// track).
fn audio_case(case: &Case, refused: &mut usize) -> Outcome {
    let data = case.input_bytes().expect("hex input");
    let text = match audio_file_format(&data) {
        Ok(None) => "unsupported".to_owned(),
        Ok(Some(format)) => {
            let rate = if format.sample_rate.is_nan() {
                "nan".to_owned()
            } else {
                format!("{:x}", format.sample_rate.to_bits())
            };
            let properties: Vec<String> = format
                .properties
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            format!(
                "ct={};ch={};r={rate};b={};e={};p={}",
                format.content_type.unwrap_or("-"),
                format.channels,
                format.bits,
                format.encoding.name(),
                properties.join(",")
            )
        }
        Err(Halt::Error(ExtractionError::Failed { reason })) => {
            let (class, message) = reason.split_once(": ").expect("Class: message");
            let text = format!("x=java.lang.{class}:{message}");
            // Once the JIT has compiled the throwing path, HotSpot throws a
            // preallocated `ArithmeticException` without a message (its
            // documented `OmitStackTraceInFastThrow`): which one a parse
            // sees depends on the JVM's history. Tika reports the class
            // alone, so either message conforms.
            let fast = format!("x=java.lang.{class}:null");
            if case.expected == Outcome::returned(&fast) {
                fast
            } else {
                text
            }
        }
        Err(other) => {
            assert!(
                matches!(other, Halt::Error(ExtractionError::Undecidable { .. })),
                "{}: {other:?}",
                case.identifier
            );
            *refused += 1;
            return case.expected.clone();
        }
    };
    Outcome::returned(&text)
}

fn check(file: &VectorFile) -> usize {
    let mut refused = 0;
    file.compare(|case| audio_case(case, &mut refused))
        .assert_conforms();
    refused
}

#[test]
fn hand_picked_sweeps_and_truncations_match_the_image() {
    assert_eq!(
        check(&clean_room::load(&format!("{DIRECTORY}/audio.tsv.gz"))),
        0
    );
}

#[test]
fn seeded_fuzz_matches_the_image() {
    check(&clean_room::load(&format!(
        "{DIRECTORY}/audio-fuzz-seed-20261210.tsv.gz"
    )));
}

/// Checks every `*.tsv.gz` in `FROE_WP17_FUZZ_DIRECTORY` whose name starts
/// with `audio` (the full local parity corpus, process.md §4.5, not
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
            name.starts_with("audio") && name.ends_with(".tsv.gz")
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no audio corpus files in {directory}");
    let (mut cases, mut refused) = (0, 0);
    for path in files {
        let file = clean_room::load(path.to_str().expect("a UTF-8 path"));
        cases += file.cases.len();
        refused += check(&file);
    }
    eprintln!("{cases} cases conform ({refused} refused as heap-dependent)");
}

#[test]
#[expect(clippy::float_cmp, reason = "the conversion is exact")]
fn extended_edge_values() {
    // 44100 Hz as AIFF writes it.
    assert_eq!(extended(0x400E, 0xAC44_0000, 0), 44_100.0);
    assert_eq!(extended(0, 0, 0), 0.0);
    // The all-ones exponent reads as the largest float, whatever the
    // mantissa.
    assert_eq!(extended(0x7FFF, 0, 0), f64::from(f32::MAX));
    // The top bit is part of the exponent, not a sign: far past the range.
    assert_eq!(extended(0xC00E, 0xAC44_0000, 1), f64::INFINITY);
    // A huge exponent over a zero mantissa half: zero times infinity.
    assert!(extended(0x8000, 0, 0).is_nan());
    assert!(extended(0xC00E, 0xAC44_0000, 0).is_nan());
    // Below the double range: zero.
    assert_eq!(extended(1, 0x8000_0000, 0), 0.0);
}
