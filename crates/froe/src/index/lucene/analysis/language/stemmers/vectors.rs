//! Replays the judge's vectors for what no factory reaches: the deprecated
//! French and Dutch filters, `String.toLowerCase(Locale)` and the parsed
//! RSLP rules. The factories' own vectors are replayed by
//! `tests/lucene_language/stemmers.rs`; the format is
//! `tests/fixtures/lucene-language/README.md`'s.

use std::fmt::Write as _;

use super::super::{Term, TermStream};
use super::rslp::{Exceptions, Steps, galician_steps, portuguese_steps};
use super::{Stemmer, dutch_default_dictionary, jdk_text};

fn fixture(name: &str) -> String {
    super::super::fixtures::fixture_text(&format!("stemmers/{name}"))
}

fn hex(units: &[u16]) -> String {
    units.iter().fold(String::new(), |mut text, unit| {
        let _ = write!(text, "{unit:04x}");
        text
    })
}

/// The judge's escapes: `\\`, or `\u` and four hex digits for one unit.
fn unescape(text: &str) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut built = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        if units[at] == u16::from(b'\\') && units[at + 1] == u16::from(b'u') {
            let digits = String::from_utf16(&units[at + 2..at + 6]).expect("hex digits");
            built.push(u16::from_str_radix(&digits, 16).expect("hex"));
            at += 6;
        } else if units[at] == u16::from(b'\\') {
            built.push(units[at + 1]);
            at += 2;
        } else {
            built.push(units[at]);
            at += 1;
        }
    }
    built
}

/// The preset tokenizer's tokens: (text, keyword).
fn preset_tokens(line: &str) -> Vec<(Vec<u16>, bool)> {
    if line.is_empty() {
        return Vec::new();
    }
    line.split('\t')
        .map(|raw| {
            let (keyword, raw) = raw
                .strip_prefix('!')
                .map_or((false, raw), |rest| (true, rest));
            let text = raw.split_once("@@").map_or(raw, |(text, _)| text);
            (unescape(text), keyword)
        })
        .collect()
}

/// One case: its input, its terms in hex, and the exception Lucene threw
/// after them, if it threw (class and message).
type Case = (String, Vec<String>, Option<(String, String)>);

fn cases(text: &str) -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "in" => cases.push((fields[1..].join("\t"), Vec::new(), None)),
            "token" => cases
                .last_mut()
                .expect("a case")
                .1
                .push(fields[1].to_owned()),
            "error" => {
                cases.last_mut().expect("a case").2 =
                    Some((fields[1].to_owned(), fields[2..].join("\t")));
            }
            _ => {}
        }
    }
    cases
}

fn replay_old(name: &str, stemmer: &Stemmer) {
    let filter = super::stem_filter(stemmer.clone());
    let mut failures = Vec::new();
    let all = cases(&fixture(name));
    for (input, terms, error) in &all {
        let stream = TermStream {
            terms: preset_tokens(input)
                .into_iter()
                .map(|(text, keyword)| {
                    let mut term = Term::new("", 0, 0);
                    term.term = text;
                    term.keyword = keyword;
                    term
                })
                .collect(),
            ..TermStream::default()
        };
        let filtered = filter.filter(stream);
        let produced = (
            filtered
                .terms
                .iter()
                .map(|term| hex(&term.term))
                .collect::<Vec<_>>(),
            filtered
                .failure
                .map(|exception| (exception.class, exception.message)),
        );
        let expected = (terms.clone(), error.clone());
        if produced != expected {
            failures.push(format!("{input:?}: lucene {expected:?}, froe {produced:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{name}: {} of {} differ: {:?}",
        failures.len(),
        all.len(),
        &failures[..failures.len().min(5)]
    );
}

#[test]
fn french_string_stemmer_matches_lucene() {
    replay_old("old-french.tsv", &Stemmer::French);
}

#[test]
fn dutch_string_stemmer_matches_lucene() {
    replay_old("old-dutch.tsv", &Stemmer::Dutch { dictionary: None });
}

#[test]
fn dutch_string_stemmer_with_its_dictionary_matches_lucene() {
    let dictionary = Some(dutch_default_dictionary());
    replay_old("old-dutch-dict.tsv", &Stemmer::Dutch { dictionary });
}

/// `String.toLowerCase(Locale)` for the four locales the string stemmers use.
#[test]
fn locale_lower_casing_matches_the_jvm() {
    for tag in ["de-DE", "fr-FR", "nl-NL", "pt-BR"] {
        let text = fixture(&format!("lower-{tag}.tsv"));
        let mut input = Vec::new();
        let mut failures = Vec::new();
        for line in text.lines().skip(1) {
            match line.split_once('\t') {
                Some(("in", escaped)) => input = unescape(escaped),
                Some(("lower", expected)) => {
                    let produced = hex(&jdk_text::lower_case_with_locale(&input));
                    if produced != expected {
                        failures.push((
                            String::from_utf16_lossy(&input),
                            expected.to_owned(),
                            produced,
                        ));
                    }
                }
                _ => {}
            }
        }
        assert!(failures.is_empty(), "{tag}: {failures:?}");
    }
}

/// The dump the judge takes of `RSLPStemmerBase.parse`, from froe's parse.
fn dump(steps: &Steps) -> Vec<String> {
    let mut names: Vec<&String> = steps.keys().collect();
    names.sort();
    let mut lines = Vec::new();
    for name in names {
        let step = &steps[name];
        let suffixes = step.suffixes.as_ref().map_or_else(
            || "-".to_owned(),
            |suffixes| {
                suffixes
                    .iter()
                    .map(|suffix| hex(suffix))
                    .collect::<Vec<_>>()
                    .join(",")
            },
        );
        lines.push(format!("step\t{name}\t{}\t{suffixes}", step.minimum));
        for rule in &step.rules {
            let (kind, exceptions) = match &rule.exceptions {
                Exceptions::None => ("Rule", "-".to_owned()),
                Exceptions::Suffixes(suffixes) => (
                    "RuleWithSuffixExceptions",
                    suffixes
                        .iter()
                        .map(|suffix| hex(suffix))
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                Exceptions::Words(words) => {
                    let mut words: Vec<String> = words.iter().map(|word| hex(word)).collect();
                    words.sort();
                    ("RuleWithSetExceptions", words.join(","))
                }
            };
            lines.push(format!(
                "rule\t{kind}\t{}\t{}\t{}\t{exceptions}",
                hex(&rule.suffix),
                rule.minimum,
                hex(&rule.replacement)
            ));
        }
    }
    lines
}

#[test]
fn rslp_rules_parse_as_lucene_parses_them() {
    for (name, steps) in [
        ("rslp-pt.tsv", portuguese_steps()),
        ("rslp-gl.tsv", galician_steps()),
    ] {
        let text = fixture(name);
        let expected: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(dump(steps), expected, "{name}");
    }
}
