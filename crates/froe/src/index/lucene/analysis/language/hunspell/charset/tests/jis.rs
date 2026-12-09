//! `x-JISAutoDetect` as an `InputStreamReader` over a resource Oak opens
//! reads it: the decoder chooses among `ISO-2022-JP`, `EUC-JP` and
//! `Shift_JIS` from the bytes of the read that brings the first byte that
//! is not plain ASCII.

use std::fmt::Write as _;

use crate::index::lucene::analysis::language::hunspell::text::read_lines;
use crate::sha256::{Sha256, lower_hex};

/// `JisJudge.filler`.
fn filler(index: usize) -> u8 {
    if index % 61 == 60 {
        b'\n'
    } else {
        b'a' + (index % 26) as u8
    }
}

fn build(segments: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for segment in segments.split(',').filter(|segment| !segment.is_empty()) {
        if let Some(count) = segment.strip_prefix('a') {
            bytes.extend((0..count.parse().expect("a count")).map(filler));
        } else {
            let hex = &segment[1..];
            bytes.extend(
                (0..hex.len())
                    .step_by(2)
                    .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex")),
            );
        }
    }
    bytes
}

/// What the judge prints for one stream.
fn outcome(bytes: &[u8]) -> String {
    let Some(units) = decode(bytes) else {
        return String::from("error");
    };
    let lines: Vec<String> = read_lines(&units)
        .into_iter()
        .map(|line| {
            line.iter().fold(String::new(), |mut text, unit| {
                write!(text, "{unit:04x}").expect("writing to a string");
                text
            })
        })
        .collect();
    let text = format!("lines\t{}", lines.join("|"));
    if text.len() < 300 {
        return text;
    }
    let mut sha = Sha256::new();
    sha.update(&text.as_bytes()["lines\t".len()..]);
    format!("sha256\t{}", lower_hex(&sha.finish()))
}

/// `fixtures/lucene-language/jis/vectors.tsv`: `JisJudge.java` over
/// `gen_jis.py`'s cases, the first non-ASCII byte near each multiple of
/// 8,192 bytes from the reader's start. `FROE_JIS_VECTORS` names
/// another file of the format, such as a larger local run.
#[test]
fn decodes_as_the_image_jvm_reads_oak_streams() {
    let path = std::env::var("FROE_JIS_VECTORS").unwrap_or_else(|_| "jis/vectors.tsv".into());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        crate::index::lucene::analysis::language::fixtures::fixture_text(&path)
    });
    let mut lines = text.lines();
    let mut count = 0;
    let mut differing = Vec::new();
    while let Some(case) = lines.next() {
        let fields: Vec<&str> = case.split('\t').collect();
        assert_eq!(fields[0], "case", "{case}");
        let expected = lines.next().expect("an outcome");
        assert_ne!(
            expected, "mismatch",
            "the judge's streams disagree on {case}"
        );
        let expected = if expected.starts_with("error\t") {
            "error"
        } else {
            expected
        };
        let skip: usize = fields[1].parse().expect("a skip");
        let produced = outcome(&build(fields[2])[skip..]);
        count += 1;
        if produced != expected {
            differing.push(format!("{case}: java {expected}, froe {produced}"));
        }
    }
    assert!(count > 0, "no vectors in {path}");
    assert!(
        differing.is_empty(),
        "{} of {count} differ; first: {:?}",
        differing.len(),
        &differing[..differing.len().min(5)]
    );
}

#[test]
fn a_lone_hiragana_in_the_first_read_reads_as_shift_jis() {
    // "あ" in EUC-JP is two half-width katakana in Shift_JIS; with one
    // hiragana the heuristic prefers Shift_JIS.
    assert_eq!(decode(b"a\xa4\xa2"), Some(vec![0x61, 0xff64, 0xff62]));
    assert_eq!(decode(b"\xa4\xa2\xa4\xa4"), Some(vec![0x3042, 0x3044]));
}

#[test]
fn the_choice_sees_only_the_read_that_brought_the_first_byte() {
    let mut bytes = vec![b'a'; 8190];
    bytes.extend_from_slice(b"\xa4\xa2\xa4\xa4");
    let decoded = decode(&bytes).expect("decodes");
    assert_eq!(&decoded[8190..], &[0xff64, 0xff62, 0xff64, 0xff64]);
}

#[test]
fn an_escape_chooses_iso_2022_jp() {
    assert_eq!(decode(b"\x1b$B$\"\x1b(B"), Some(vec![0x3042]));
}

/// The whole stream through `x-JISAutoDetect`.
fn decode(bytes: &[u8]) -> Option<Vec<u16>> {
    super::for_name("x-JISAutoDetect")
        .expect("x-JISAutoDetect")
        .decode(bytes)
}
