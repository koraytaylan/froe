//! The break iterator against the JDK's own boundaries.

use super::ThaiWordFilter;
use crate::index::lucene::analysis::custom::ThaiWordBreaker;
use crate::index::lucene::analysis::language::{
    LanguageFilter, MatchVersion, StreamEnd, Term, TermStream,
};

/// The word boundaries the JDK's Thai iterator reports for a text after
/// `setText`: every `next()` until `DONE`, without the initial 0.
fn word_breaks(units: &[u16]) -> Vec<i32> {
    let mut breaker = ThaiWordBreaker::new(units).expect("DBBI_AVAILABLE");
    std::iter::from_fn(|| {
        Some(breaker.next()).filter(|&position| position != ThaiWordBreaker::DONE)
    })
    .collect()
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `ThaiWordFilter`'s static probe: `DBBI_AVAILABLE` is whether 4 is a
/// boundary of this text, and it is true in the image.
#[test]
fn the_availability_probe_finds_its_boundary() {
    assert!(word_breaks(&units("ภาษาไทย")).contains(&4));
}

/// What the image's JVM printed for this sentence.
#[test]
fn a_sentence_breaks_where_the_jdk_breaks_it() {
    assert_eq!(
        word_breaks(&units("ภาษาไทยเป็นภาษาราชการ")),
        [4, 7, 11, 15, 21]
    );
}

#[test]
fn an_empty_text_has_no_break() {
    assert_eq!(word_breaks(&[]), Vec::new());
}

/// Every segment of a token reports the token's own stop: the filter pulls
/// nothing from its input while it emits the segments.
#[test]
fn segments_keep_the_stop_of_their_token() {
    let mut term = Term::new("ภาษาไทย", 0, 7);
    term.stop = StreamEnd {
        position_increment: 0,
        offset: 9,
    };
    let filtered = ThaiWordFilter::new(MatchVersion::Lucene47).filter(TermStream {
        terms: vec![term],
        end: StreamEnd::default(),
        failure: None,
    });
    let texts: Vec<String> = filtered.terms.iter().map(Term::text).collect();
    assert_eq!(texts, ["ภาษา", "ไทย"]);
    assert!(filtered.terms.iter().all(|part| part.stop.offset == 9));
    assert_eq!(filtered.terms[1].start_offset, 4);
}

/// Every boundary vector the judge recorded: `hex text` then the breaks
/// the JDK's `next()` returned, comma-separated (`-` for none).
#[test]
fn boundaries_match_the_jdk() {
    let text =
        crate::index::lucene::analysis::language::fixtures::fixture_text("thai/boundaries.tsv");
    let mut checked = 0;
    let mut failures = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (hex, expected) = line.split_once('\t').expect("two columns");
        let input: Vec<u16> = (0..hex.len() / 4)
            .map(|at| u16::from_str_radix(&hex[at * 4..at * 4 + 4], 16).expect("hex"))
            .collect();
        let expected: Vec<i32> = if expected == "-" {
            Vec::new()
        } else {
            expected
                .split(',')
                .map(|value| value.parse().expect("a boundary"))
                .collect()
        };
        let produced = word_breaks(&input);
        if produced != expected {
            failures.push(format!("{hex}: jdk {expected:?} froe {produced:?}"));
        }
        checked += 1;
    }
    assert!(checked > 1000, "only {checked} vectors");
    assert!(
        failures.is_empty(),
        "{} of {checked} differ:\n{}",
        failures.len(),
        failures[..failures.len().min(5)].join("\n")
    );
}
