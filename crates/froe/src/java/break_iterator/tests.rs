//! The word iterators against the pinned JDK: every vector
//! `WordBreakProbe.java` recorded (`tests/fixtures/clean-room/wp8-break-casing/`),
//! through the clean-room harness. The Thai iterator is also held to
//! `lucene-language/thai` by `language::thai`.
//!
//! Spec: `docs/clean-room/spec-java-breakiterator.md`. Written clean-room;
//! no JDK or prior-port source consulted.

use super::BreakIterator;

use crate::clean_room;

use clean_room::{Case, Outcome, VectorFile};

/// The Rust answer to one `next/LOCALE/ID` or `isBoundary/LOCALE/ID` case.
fn answer(case: &Case) -> Outcome {
    let text = case.input_utf16().expect("an escaped input");
    let mut parts = case.identifier.split('/');
    let (Some(kind), Some(locale)) = (parts.next(), parts.next()) else {
        panic!("case id {}", case.identifier);
    };
    let mut words = match locale {
        "root" => BreakIterator::root_words(&text),
        "th" => BreakIterator::thai_words(&text),
        other => panic!("locale {other}"),
    };
    match kind {
        "next" => {
            let mut boundaries = Vec::new();
            loop {
                let next = words.next();
                if next == BreakIterator::DONE {
                    break;
                }
                assert_eq!(words.current(), next);
                boundaries.push(next.to_string());
            }
            Outcome::returned(&boundaries.join(","))
        }
        "isBoundary" => Outcome::returned(
            &(0..=text.len())
                .map(|offset| if words.is_boundary(offset) { '1' } else { '0' })
                .collect::<String>(),
        ),
        other => panic!("case kind {other}"),
    }
}

fn conforms(vectors: &VectorFile) {
    vectors.compare(answer).assert_conforms();
}

#[test]
fn hand_picked_texts_break_as_the_image_does() {
    conforms(&clean_room::load("wp8-break-casing/word-break-hand.tsv"));
}

#[test]
fn random_texts_break_as_the_image_does_under_the_base_rules() {
    conforms(&clean_room::load(
        "wp8-break-casing/root-fuzz-seed-20261212.tsv.gz",
    ));
}

#[test]
fn random_texts_break_as_the_image_does_under_the_thai_rules() {
    conforms(&clean_room::load(
        "wp8-break-casing/th-fuzz-seed-20261212.tsv.gz",
    ));
}

/// The large local runs `docs/clean-room/process.md` asks for: set
/// `FROE_WP8_FUZZ` to `:`-separated vector files written by
/// `WordBreakProbe.java fuzz` or `CasingProbe.java fuzz` with a large count.
#[test]
#[ignore = "needs locally generated vector files"]
fn large_local_fuzz_runs_conform() {
    let paths = std::env::var("FROE_WP8_FUZZ").expect("FROE_WP8_FUZZ");
    for path in paths.split(':') {
        let bytes = std::fs::read(path).expect("read a vector file");
        let gzipped = std::path::Path::new(path)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"));
        let bytes = if gzipped {
            clean_room::gzip::gunzip(&bytes).expect("gunzip")
        } else {
            bytes
        };
        let text = String::from_utf8(bytes).expect("UTF-8");
        let vectors = VectorFile::parse(path, &text).expect("a vector file");
        let comparison = if vectors.metadata.get("probe").map(String::as_str) == Some("CasingProbe")
        {
            vectors.compare(|case| {
                let text = case.input_utf16().expect("an escaped input");
                Outcome::returned_utf16(&super::super::to_lower_case(&text))
            })
        } else {
            vectors.compare(answer)
        };
        eprintln!("{path}: {} cases", comparison.compared);
        comparison.assert_conforms();
    }
}

/// `ThaiWordFilter.DBBI_AVAILABLE` asks for a boundary at 4 in "ภาษาไทย".
#[test]
fn the_thai_iterator_finds_the_availability_boundary() {
    let text: Vec<u16> = "ภาษาไทย".encode_utf16().collect();
    let words = BreakIterator::thai_words(&text);
    assert!(words.is_boundary(4));
    assert!(!words.is_boundary(3));
}

#[test]
fn fifty_thousand_thai_chars_segment_promptly() {
    for ch in [0x0E01_u16, 0x0E03_u16] {
        let text = vec![ch; 50_000];
        let mut words = BreakIterator::thai_words(&text);
        let mut count = 0usize;
        while words.next() != BreakIterator::DONE {
            count += 1;
        }
        assert!(count > 0);
    }
}
