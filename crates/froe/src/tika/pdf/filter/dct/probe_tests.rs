//! `DCTDecode` and the JPEG reader against `ImageioJpegProbe.java`'s
//! results from the pinned image (`tests/fixtures/clean-room/
//! wp15-imageio-jpeg/`, spec-java-imageio-jpeg.md).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::reader::Reader;
use super::stream::ImageStream;
use super::{Thrown, decode_thrown, lcms};
use crate::clean_room::{self, Case, Outcome, VectorFile};
use crate::tika::Undecidable;

const DIRECTORY: &str = "wp15-imageio-jpeg";

fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[2 * index..2 * index + 2], 16).expect("hex"))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The bases of a file: its `base/NAME` cases.
fn bases(file: &VectorFile) -> HashMap<String, Vec<u8>> {
    file.cases
        .iter()
        .filter_map(|case| {
            let name = case.identifier.strip_prefix("base/")?;
            Some((name.to_owned(), from_hex(&case.input)))
        })
        .collect()
}

/// A case's input: hex, or a base with edits (see the probe's header).
fn input(case: &Case, bases: &HashMap<String, Vec<u8>>) -> Vec<u8> {
    let Some(reference) = case.input.strip_prefix('@') else {
        return from_hex(&case.input);
    };
    let mut parts = reference.split(';');
    let mut data = bases[parts.next().expect("a base")].clone();
    for part in parts {
        let (kind, argument) = part.split_at(1);
        let pair = || {
            let (first, second) = argument.split_once(',').expect("a pair");
            (first.parse::<usize>().expect("a position"), second)
        };
        match kind {
            "t" => data.truncate(argument.parse().expect("a length")),
            "x" => {
                let (at, value) = pair();
                data[at] ^= u8::from_str_radix(value, 16).expect("hex");
            }
            "i" => {
                let (at, bytes) = pair();
                data.splice(at..at, from_hex(bytes));
            }
            "d" => {
                let (at, count) = pair();
                data.drain(at..at + count.parse::<usize>().expect("a count"));
            }
            "p" => {
                data.splice(0..0, from_hex(argument));
            }
            "a" => data.extend(from_hex(argument)),
            _ => panic!("unknown edit {part}"),
        }
    }
    data
}

/// `Throwable.toString()`'s parts.
fn class_and_message(thrown: &Thrown) -> (String, Option<String>) {
    match thrown {
        Thrown::Iio(message) => (
            "javax.imageio.IIOException".to_owned(),
            Some(message.clone()),
        ),
        Thrown::Io(message) => ("java.io.EOFException".to_owned(), message.clone()),
        Thrown::Cmm(message) => ("java.awt.color.CMMException".to_owned(), message.clone()),
        Thrown::NegativeArraySize(size) => (
            "java.lang.NegativeArraySizeException".to_owned(),
            Some(size.to_string()),
        ),
        Thrown::Runtime(text) => match text.split_once(": ") {
            Some((class, message)) => (class.to_owned(), Some(message.to_owned())),
            None => (text.clone(), None),
        },
        Thrown::Refused(..) => unreachable!("refusals are not compared"),
    }
}

fn threw(class: &str, message: Option<&str>) -> Outcome {
    match message {
        Some(text) => Outcome::threw(class, text),
        None => Outcome::threw_without_message(class),
    }
}

/// `DCTFilter.decode`'s outcome; `None` when froe refuses.
fn decode_outcome(data: &[u8]) -> Option<Outcome> {
    match decode_thrown(data) {
        Ok(bytes) => Some(Outcome::returned(&format!(
            "OK:{}:{}",
            bytes.len(),
            hex(&crate::md5::md5(&bytes))
        ))),
        Err(Thrown::Refused(..)) => None,
        // `DCTFilter` wraps a `CMMException` in an `IOException`.
        Err(Thrown::Cmm(message)) => Some(Outcome::threw(
            "java.io.IOException",
            &match message {
                Some(text) => format!("java.awt.color.CMMException: {text}"),
                None => "java.awt.color.CMMException".to_owned(),
            },
        )),
        Err(thrown) => {
            let (class, message) = class_and_message(&thrown);
            Some(threw(&class, message.as_deref()))
        }
    }
}

/// One reader step's result, as the probe prints it.
fn step(reader: &mut Reader<'_>, step: char) -> Result<String, Thrown> {
    Ok(match step {
        'm' => {
            reader.image_metadata()?;
            "meta".to_owned()
        }
        'c' => match reader.image_metadata()?.channels() {
            Some(count) => format!("channels={count}"),
            None => "channels=none".to_owned(),
        },
        'a' => format!("adobe={}", reader.image_metadata()?.adobe_transform()?),
        'r' => {
            let image = reader.read()?;
            format!(
                "img:{}:{}:{}",
                image.color_components,
                image.bands,
                hex(&crate::md5::md5(&image.samples))
            )
        }
        'R' => {
            let raster = reader.read_raster()?;
            format!(
                "ras:{}:{}",
                raster.bands,
                hex(&crate::md5::md5(&raster.samples))
            )
        }
        's' => {
            reader.stream().seek(0)?;
            "seek".to_owned()
        }
        'l' => {
            if reader.stream().read_byte() != 0x0a {
                reader.stream().seek(0)?;
            }
            "lf".to_owned()
        }
        other => panic!("unknown step {other}"),
    })
}

/// The steps on one reader; `None` when one is refused.
fn run_steps(data: &[u8], steps: &str) -> Option<String> {
    let mut reader = Reader::new(ImageStream::new(data));
    let mut out = Vec::new();
    for letter in steps.chars() {
        let result = match step(&mut reader, letter) {
            Ok(text) => text,
            Err(Thrown::Refused(..)) => return None,
            Err(thrown) => match class_and_message(&thrown) {
                (class, Some(message)) => format!("{class}: {message}"),
                (class, None) => class,
            },
        };
        out.push(format!("{letter}={result}@{}", reader.stream().position()));
    }
    Some(out.join(" "))
}

/// Runs `body` under both of glibc's maths builds when it reaches them;
/// `None` when the image cannot pin the outcome down.
fn decided<T: PartialEq>(body: impl Fn() -> Option<T>) -> Option<T> {
    let (first, run) = lcms::evaluate(true, &body);
    if run.beyond {
        return None;
    }
    if run.libm {
        let (second, run) = lcms::evaluate(false, &body);
        if run.beyond || second != first {
            return None;
        }
    }
    first
}

/// Two streams whose JFIF segment, declared 65,535 bytes long, makes the
/// native header see tables only and the metadata parser then refuse it:
/// a second metadata call after the native header failed on the next
/// image reads other bytes in the image than in froe (see
/// `questions/wp15.md`, "Known divergences"). `DCTFilter` never makes
/// that pair of calls; its own sequence on them conforms.
const KNOWN_INPUTS: [&str; 2] = ["@srgb;x4,ff;x5,ef", "@srgb;x22,e5;x23,13"];

/// Grid cases where froe and the image agree on every call's outcome and
/// differ only in where the stream stands after a failed metadata call
/// (three bytes; see `questions/wp15.md`, "Known divergences"). No
/// caller can see that position: `DCTFilter` seeks before every later
/// use, and the same input's decode conforms.
const KNOWN_POSITIONS: [&str; 1] = ["steps/mr/grid/dri/srgb/3/4070"];

/// A call sequence's text without the stream positions.
fn without_positions(text: &str) -> String {
    text.split(' ')
        .map(|part| part.rsplit_once('@').map_or(part, |(head, _)| head))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a reader call sequence is one `DCTFilter` makes: the optional
/// line-feed check, the channel count, `read` and `readRaster` as
/// they are needed, then the Adobe transform.
fn dct_filter_sequence(steps: &str) -> bool {
    let rest = steps.strip_prefix('l').unwrap_or(steps);
    let Some(rest) = rest.strip_prefix('c') else {
        return false;
    };
    let rest = rest.strip_prefix('r').unwrap_or(rest);
    let rest = rest.strip_prefix('R').unwrap_or(rest);
    matches!(rest, "" | "a")
}

/// Whether a reader call sequence moves the stream (`s`) right after a
/// call the image failed: froe does not model what the image's next call
/// then does (see `questions/wp15.md`, "Known divergences").
fn seeks_after_failure(steps: &str, expected: &Outcome) -> bool {
    let Outcome::Returned { result } = expected else {
        return false;
    };
    let results: Vec<&str> = result.split(' ').collect();
    steps.char_indices().skip(1).any(|(index, step)| {
        step == 's'
            && results
                .get(index - 1)
                .is_some_and(|previous| previous.contains("Exception"))
    })
}

/// A call sequence's text with every `ArrayIndexOutOfBoundsException`
/// message dropped.
fn without_index_messages(text: &str) -> String {
    const CLASS: &str = "ArrayIndexOutOfBoundsException";
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(CLASS) {
        out.push_str(&rest[..at + CLASS.len()]);
        rest = &rest[at + CLASS.len()..];
        if rest.starts_with(": ") {
            rest = &rest[rest.find('@').unwrap_or(rest.len())..];
        }
    }
    out.push_str(rest);
    out
}

/// Compares a file; returns the number of cases froe refuses and the
/// number of known divergences accepted.
fn check(file: &VectorFile) -> (usize, usize) {
    let bases = bases(file);
    let (mut refused, mut known) = (0, 0);
    let comparison = file.compare(|case| {
        let data = input(case, &bases);
        // A decode the image never finished (the probe gave up on it after
        // 30 s): froe must refuse it as a hang.
        if matches!(&case.expected, Outcome::Threw { class, .. } if class.ends_with("$NoResult")) {
            assert!(
                matches!(decode_thrown(&data), Err(Thrown::Refused(Undecidable::Hang, _))),
                "{}: the image never returns, froe does",
                case.identifier
            );
            refused += 1;
            return case.expected.clone();
        }
        let outcome = if let Some(rest) = case.identifier.strip_prefix("steps/") {
            let steps = rest.split('/').next().unwrap_or_default();
            let outcome = decided(|| run_steps(&data, steps)).map(|text| Outcome::returned(&text));
            if outcome.as_ref() != Some(&case.expected)
                && (KNOWN_INPUTS.contains(&case.input.as_str())
                    || seeks_after_failure(steps, &case.expected)
                    || (KNOWN_POSITIONS.contains(&case.identifier.as_str())
                        && matches!((&outcome, &case.expected),
                            (Some(Outcome::Returned { result }), Outcome::Returned { result: expected })
                                if without_positions(result) == without_positions(expected))))
            {
                assert!(
                    !dct_filter_sequence(steps),
                    "{}: DCTFilter's own sequence diverges",
                    case.identifier
                );
                known += 1;
                return case.expected.clone();
            }
            outcome
        } else {
            decode_outcome(&data)
        };
        match outcome {
            None => {
                refused += 1;
                case.expected.clone()
            }
            // HotSpot drops the message of an implicit exception it throws
            // often enough from compiled code (`OmitStackTraceInFastThrow`):
            // the message depends on the JVM's history, so either is right.
            Some(Outcome::Threw { class, .. })
                if matches!(&case.expected, Outcome::Threw { class: expected, message }
                    if *expected == class && message == "\\N") =>
            {
                case.expected.clone()
            }
            // The same inside a call sequence's text: an
            // `ArrayIndexOutOfBoundsException` the image reported bare.
            Some(Outcome::Returned { result })
                if matches!(&case.expected, Outcome::Returned { result: expected }
                    if expected.contains("ArrayIndexOutOfBoundsException@")
                        && without_index_messages(expected) == without_index_messages(&result)) =>
            {
                case.expected.clone()
            }
            Some(outcome) => outcome,
        }
    });
    comparison.assert_conforms();
    (refused, known)
}

#[test]
fn hand_built_streams_match_the_image() {
    let (refused, known) = check(&clean_room::load(&format!("{DIRECTORY}/cases.tsv.gz")));
    assert_eq!(
        (refused, known),
        (0, 0),
        "hand-built cases refused or excused"
    );
}

#[test]
fn reader_call_sequences_match_the_image() {
    let (refused, known) = check(&clean_room::load(&format!("{DIRECTORY}/steps.tsv.gz")));
    assert_eq!(refused, 0, "step cases refused");
    // The known divergences, counted so that a change in either direction
    // shows: 527 seeks after a failed call, 8 on the two known inputs.
    assert_eq!(known, 535, "known step divergences");
}

#[test]
fn seeded_fuzz_matches_the_image() {
    check(&clean_room::load(&format!(
        "{DIRECTORY}/fuzz-seed-20261210.tsv.gz"
    )));
}

/// The black-box grid around the metadata parser's 4096-byte window:
/// overrun tables, long and split segments ending at every offset near the
/// window's end, fill bytes, out-of-place segments.
#[test]
fn window_grid_matches_the_image() {
    let (refused, known) = check(&clean_room::load(&format!("{DIRECTORY}/grid.tsv.gz")));
    assert_eq!((refused, known), (0, 1), "grid cases refused or excused");
}

/// Checks every `*.tsv.gz` in `FROE_WP15_FUZZ_DIRECTORY` (the full local
/// parity corpus, process.md §4.5, not committed).
#[test]
#[ignore = "runs the uncommitted 10^6-case corpus; set FROE_WP15_FUZZ_DIRECTORY"]
fn full_parity_corpus_matches_the_image() {
    let directory =
        std::env::var("FROE_WP15_FUZZ_DIRECTORY").expect("set FROE_WP15_FUZZ_DIRECTORY");
    let mut files: Vec<_> = std::fs::read_dir(&directory)
        .expect("read the corpus directory")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.to_string_lossy().ends_with(".tsv.gz"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no corpus files in {directory}");
    let (mut cases, mut refused, mut failed) = (0, 0, 0);
    for path in files {
        let file = clean_room::load(path.to_str().expect("a UTF-8 path"));
        cases += file.cases.len();
        // Every file is checked, whatever an earlier one gave.
        match std::panic::catch_unwind(|| check(&file)) {
            Ok((file_refused, file_known)) => {
                assert_eq!(file_known, 0, "fuzz cases are never excused");
                refused += file_refused;
            }
            Err(_) => failed += 1,
        }
    }
    assert_eq!(failed, 0, "{failed} corpus files diverge (listed above)");
    eprintln!("{cases} cases conform ({refused} refused)");
}
