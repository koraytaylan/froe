//! The older versions' chains, against the image.
//!
//! `tests/fixtures/lucene-language/analyzers/<Class>-LUCENE_<nn>.tsv` ran
//! each class at an older version over inputs of plain words and spaces —
//! text every `StandardTokenizer` grammar since the classic one splits
//! alike — so replaying them through the 4.7 grammar and then the chain's
//! own filters checks every version branch of the filters. A chain whose
//! tokenizer is not the standard one is skipped: its tokens are the
//! generic half's.

use std::fmt::Write as _;

use super::{Tokenizer, analyzer, standard_tokens};
use crate::index::lucene::analysis::language::{MatchVersion, TermStream};

const VERSIONS: [&str; 6] = [
    "LUCENE_30",
    "LUCENE_31",
    "LUCENE_32",
    "LUCENE_36",
    "LUCENE_40",
    "LUCENE_44",
];

/// One case: the input text, and the rendered tokens and end Lucene gave.
struct Case {
    input: Vec<u16>,
    rendered: Vec<String>,
}

fn cases(text: &str) -> (String, Vec<Case>) {
    let mut lines = text.lines();
    let header = lines.next().expect("a job line");
    let target = header.split('\t').nth(2).expect("a target").to_owned();
    let mut cases: Vec<Case> = Vec::new();
    for line in lines {
        let (kind, rest) = line.split_once('\t').expect("a tagged line");
        match kind {
            "in" => cases.push(Case {
                input: unescape(rest),
                rendered: Vec::new(),
            }),
            _ => cases
                .last_mut()
                .expect("a case")
                .rendered
                .push(line.to_owned()),
        }
    }
    (target, cases)
}

fn unescape(text: &str) -> Vec<u16> {
    // The simple inputs hold no escapes beyond what UTF-16 carries.
    assert!(!text.contains('\\'), "simple inputs are unescaped");
    text.encode_utf16().collect()
}

fn render(stream: &TermStream) -> Vec<String> {
    let mut lines: Vec<String> = stream
        .terms
        .iter()
        .map(|term| {
            let hex = term.term.iter().fold(String::new(), |mut hex, unit| {
                let _ = write!(hex, "{unit:04x}");
                hex
            });
            format!(
                "token\t{hex}\t{}\t{}\t{}\t{}\t{}\t{}",
                term.position_increment,
                term.position_length,
                term.start_offset,
                term.end_offset,
                term.token_type,
                u8::from(term.keyword)
            )
        })
        .collect();
    lines.push(format!(
        "end\t{}\t{}",
        stream.end.position_increment, stream.end.offset
    ));
    lines
}

fn fixture(name: &str) -> Option<String> {
    crate::index::lucene::analysis::language::fixtures::fixture_bytes(&format!("analyzers/{name}"))
        .map(|bytes| String::from_utf8(bytes).expect("UTF-8 vectors"))
}

#[test]
fn older_versions_take_their_own_branches() {
    let mut replayed = 0;
    for name in crate::index::lucene::analysis::language::fixtures::fixture_names("analyzers") {
        let Some(version) = VERSIONS
            .iter()
            .find(|version| name.ends_with(&format!("-{version}.tsv")))
        else {
            continue;
        };
        let (target, cases) = cases(&fixture(&name).expect("readable"));
        let version = MatchVersion::parse_leniently(version).expect("a version");
        let built =
            analyzer(&target, version, None).unwrap_or_else(|error| panic!("{name}: {error}"));
        if built.tokenizer() != Tokenizer::Standard(version) {
            continue;
        }
        // Before `LUCENE_31` the grammar is the classic one, which types
        // every one of these words `<ALPHANUM>` where 4.7 says
        // `<SOUTHEAST_ASIAN>` or `<IDEOGRAPHIC>`; no filter of those chains
        // reads the type, so it is the one column not compared there.
        let classic = !version.on_or_after(MatchVersion::Lucene31);
        for case in cases {
            // Upper-casing some Greek letters decomposes them, and the
            // classic grammar splits a word at a combining mark where 4.7
            // keeps it whole: that is the tokenizer's difference, not the
            // chain's.
            if classic && case.input.iter().any(|unit| (0x300..0x370).contains(unit)) {
                continue;
            }
            let produced = render(&built.filter(standard_tokens(&case.input)));
            let (produced, expected) = if classic {
                (without_types(&produced), without_types(&case.rendered))
            } else {
                (produced, case.rendered)
            };
            assert_eq!(
                produced,
                expected,
                "{name}: {:?}",
                String::from_utf16_lossy(&case.input)
            );
        }
        replayed += 1;
    }
    assert!(replayed > 100, "only {replayed} files replayed");
}

/// The rendered lines with a token's type column blanked.
fn without_types(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let mut columns: Vec<&str> = line.split('\t').collect();
            if columns[0] == "token" {
                columns[6] = "";
            }
            columns.join("\t")
        })
        .collect()
}
