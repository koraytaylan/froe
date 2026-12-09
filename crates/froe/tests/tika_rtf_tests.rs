//! froe's RTF extraction against the image's Tika `RTFParser`.
//!
//! The corpora are `GenRtf.java`'s output (`tests/fixtures/tika/rtf/`,
//! packed in `rtf.pack.zip` as the README says, like the others) and
//! `GenRtfMore.java`'s multi-byte documents (`rtf-multibyte/`: the
//! double-byte code pages and font charsets, malformed sequences
//! included), and its picture documents (`rtf-pict/`); their `.expected` texts are what Tika 1.28.5 wrote inside
//! the running apache/sling:14 image (`extract.jsp`). froe must agree on
//! every vector it does not refuse, at the unlimited write limit and at
//! limits that cut the text short; refusals are counted and bounded.
//!
//! The charsets are `froe::java_charset`'s. `charsets.txt` and
//! `charset-decodes.txt`, which the image's JDK wrote for the charset names
//! the RTF parser resolves and for every decode it asked for over these
//! corpora, cross-check them.

#[path = "tika_vectors/corpus.rs"]
mod tika_corpus;
mod tika_vectors;

use froe::java_charset::{Charset, JdkCharsets};
use froe::tika::JavaCharsets;
use tika_corpus::judge;
use tika_vectors::{Corpus, Verdict, fixture_root};

/// How a corpus fared.
#[derive(Default)]
struct Outcome {
    /// Vector and limit pairs froe agrees on.
    agreed: usize,
    /// Vectors froe refuses, with the reason.
    refused: Vec<String>,
    /// Vectors froe answers differently on.
    differing: Vec<String>,
}

/// Judges every `.rtf` of `directory` at the unlimited limit and three
/// limits that cut its text.
fn run_corpus(directory: &str, charsets: &dyn JavaCharsets) -> Outcome {
    let mut outcome = Outcome::default();
    let corpus = Corpus::load(directory);
    let inputs = corpus.inputs("rtf");
    assert!(!inputs.is_empty(), "no vectors in {directory}");
    for name in inputs {
        let input = format!("{directory}/{name}");
        let expected = corpus.expected(name);
        let length = expected.units.len();
        let limits = [
            None,
            Some(0),
            Some(length / 2),
            Some(length.saturating_sub(1)),
        ];
        for limit in limits {
            match judge(&corpus, name, "application/rtf", &expected, limit, charsets) {
                Verdict::Agrees => outcome.agreed += 1,
                Verdict::Refused(reason) => {
                    outcome.refused.push(format!("{input}: {reason}"));
                    break;
                }
                Verdict::Differs(detail) => {
                    outcome
                        .differing
                        .push(format!("{input} limit {limit:?}:\n {detail}"));
                    break;
                }
            }
        }
    }
    outcome
}

/// Reports a corpus's refusals and fails on any difference.
fn assert_agrees(directory: &str, outcome: &Outcome) {
    eprintln!(
        "{directory}: agreed {}, refused {}",
        outcome.agreed,
        outcome.refused.len()
    );
    for line in outcome.refused.iter().take(3) {
        eprintln!("refused {line}");
    }
    assert!(
        outcome.differing.is_empty(),
        "{} vectors differ:\n{}",
        outcome.differing.len(),
        outcome
            .differing
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn rtf_text_matches_the_images_tika() {
    let outcome = run_corpus("rtf", &JdkCharsets);
    assert_agrees("rtf", &outcome);
}

/// `rtf-pict/`: pictures holding data that is not an image (RTF, PDF,
/// XML, text, archives…), with a `wzDescription`, an empty one or none,
/// in and out of `\object` — the embedded parse `RTFEmbObjHandler` runs.
#[test]
fn picture_rtf_text_matches_the_images_tika() {
    let outcome = run_corpus("rtf-pict", &JdkCharsets);
    assert_agrees("rtf-pict", &outcome);
    // The only refusals: pictures whose detected type reaches a parser froe
    // does not run.
    let other: Vec<&String> = outcome
        .refused
        .iter()
        .filter(|line| !line.contains(": froe does not reproduce org.apache.tika.parser."))
        .collect();
    assert!(other.is_empty(), "other refusals: {other:#?}");
}

#[test]
fn multibyte_rtf_text_matches_the_images_tika() {
    let outcome = run_corpus("rtf-multibyte", &JdkCharsets);
    assert_agrees("rtf-multibyte", &outcome);
    let missing: Vec<&String> = outcome
        .refused
        .iter()
        .filter(|line| line.contains("which froe does not have"))
        .collect();
    assert!(missing.is_empty(), "charsets froe lacks: {missing:?}");
}

/// `charsets.txt`: each name the RTF parser resolves (`name <name>
/// <canonical or ->`) and each single-byte charset's table (`table <name>
/// <256 units>`), as the image's JDK answers them.
#[test]
fn charset_names_and_tables_agree_with_the_images_jdk() {
    let text = std::fs::read_to_string(fixture_root().join("charsets.txt")).unwrap();
    let mut checked = 0;
    for line in text.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        match fields[..] {
            ["name", name, canonical] => {
                let resolved = Charset::for_name(name).map(Charset::name);
                assert_eq!(resolved, (canonical != "-").then_some(canonical), "{name}");
            }
            ["table", name, ref units @ ..] => {
                let bytes: Vec<u8> = (0..=255).collect();
                let expected: Vec<u16> = units
                    .iter()
                    .map(|unit| u16::from_str_radix(unit, 16).unwrap())
                    .collect();
                assert_eq!(JdkCharsets.decode(name, &bytes), Some(expected), "{name}");
            }
            _ => continue,
        }
        checked += 1;
    }
    assert!(checked > 90, "{checked} lines checked");
}

/// `charset-decodes.txt`: `<charset> <bytes as hex> <UTF-16 units as hex>`
/// (`-` for none), every multi-byte decode the RTF parser asked for over
/// `rtf/` and `rtf-multibyte/`, decoded by the image's JDK as Tika's
/// `TextExtractor.pushBytes` decodes (`REPLACE`, `decode(…, true)`,
/// `flush`).
#[test]
fn recorded_multibyte_decodes_agree_with_the_images_jdk() {
    let text = std::fs::read_to_string(fixture_root().join("charset-decodes.txt")).unwrap();
    let hex = |text: &str, width: usize| -> Vec<u16> {
        (0..text.len())
            .step_by(width)
            .map(|at| u16::from_str_radix(&text[at..at + width], 16).unwrap())
            .collect()
    };
    let mut differing = Vec::new();
    let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    for line in &lines {
        let [name, bytes, units] = line.split(' ').collect::<Vec<_>>()[..] else {
            panic!("malformed line {line}");
        };
        let bytes: Vec<u8> = hex(bytes, 2).into_iter().map(|byte| byte as u8).collect();
        let expected = hex(units.trim_start_matches('-'), 4);
        if JdkCharsets.decode(name, &bytes) != Some(expected) {
            differing.push(*line);
        }
    }
    assert!(lines.len() > 1000, "{} decodes", lines.len());
    assert!(
        differing.is_empty(),
        "{} differ: {:?}",
        differing.len(),
        &differing[..differing.len().min(5)]
    );
}
