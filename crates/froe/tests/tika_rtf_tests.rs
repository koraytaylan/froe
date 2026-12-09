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
//! The multi-byte decodes come from `charset-decodes.txt`, which the image's
//! JDK wrote for every request froe makes here: with
//! `FROE_RECORD_CHARSETS=<file>` set, the multi-byte test records those
//! requests to `<file>` instead of judging (the first phase), and
//! `CharsetDecodes.java` turns them into the table (the second).

#[path = "tika_vectors/corpus.rs"]
mod tika_corpus;
mod tika_vectors;

use std::path::Path;

use froe::tika::JavaCharsets;
use tika_corpus::judge;
use tika_vectors::{Corpus, RECORD_CHARSETS, RecordingCharsets, TableCharsets, Verdict};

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
    let charsets = TableCharsets::load();
    let outcome = run_corpus("rtf", &charsets);
    assert_agrees("rtf", &outcome);
}

/// `rtf-pict/`: pictures holding data that is not an image (RTF, PDF,
/// XML, text, archives…), with a `wzDescription`, an empty one or none,
/// in and out of `\object` — the embedded parse `RTFEmbObjHandler` runs.
#[test]
fn picture_rtf_text_matches_the_images_tika() {
    let charsets = TableCharsets::load();
    let outcome = run_corpus("rtf-pict", &charsets);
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
    let charsets = TableCharsets::load();
    if let Ok(path) = std::env::var(RECORD_CHARSETS) {
        let recording = RecordingCharsets::new(&charsets);
        run_corpus("rtf", &recording);
        run_corpus("rtf-multibyte", &recording);
        recording.write(Path::new(&path));
        return;
    }
    let outcome = run_corpus("rtf-multibyte", &charsets);
    assert_agrees("rtf-multibyte", &outcome);
    let missing: Vec<&String> = outcome
        .refused
        .iter()
        .filter(|line| line.contains("which froe does not have"))
        .collect();
    assert!(
        missing.is_empty(),
        "charset-decodes.txt lacks decodes (record them again): {missing:?}"
    );
}
