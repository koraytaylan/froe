//! The reused-matcher corpus of `docs/analysis/java-regex.md` §12.6:
//! `tests/fixtures/java-regex-matcher/java-regex-matcher.tsv`, written by
//! `MatcherVectors.java` on the pinned image's JVM (Temurin 21.0.10).
//! Every field is rendered here exactly as the generator rendered Java's
//! answers, and compared as text.

use super::{Matcher, Pattern, RegexError};
use std::fmt::Write as _;

const CORPUS: &str = include_str!("../../tests/fixtures/java-regex-matcher/java-regex-matcher.tsv");

/// Decodes the corpus notation: `«XXXX»` is one UTF-16 unit.
fn decode(text: &str) -> Vec<u16> {
    let mut units = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('«') {
        units.extend(rest[..open].encode_utf16());
        let after = &rest[open + '«'.len_utf8()..];
        let close = after.find('»').expect("an escape is closed");
        units.push(u16::from_str_radix(&after[..close], 16).expect("an escape is one unit"));
        rest = &after[close + '»'.len_utf8()..];
    }
    units.extend(rest.encode_utf16());
    units
}

/// `MatcherVectors.esc`.
fn escape(units: &[u16]) -> String {
    let mut out = String::new();
    for &unit in units {
        if (0x20..=0x7e).contains(&unit) {
            out.push(char::from(u8::try_from(unit).expect("ASCII")));
        } else {
            let _ = write!(out, "«{unit:04X}»");
        }
    }
    out
}

/// `MatcherVectors.token`: escaped, spaces as `~`.
fn token(text: &str) -> String {
    escape(&text.encode_utf16().collect::<Vec<_>>())
        .replace('~', "«007E»")
        .replace(' ', "~")
}

fn token_units(units: &[u16]) -> String {
    escape(units).replace('~', "«007E»").replace(' ', "~")
}

/// `MatcherVectors.failure`.
fn failure(error: &RegexError) -> String {
    match error {
        RegexError::Exception(exception) => {
            let simple = exception
                .class_name()
                .rsplit('.')
                .next()
                .unwrap_or_default();
            format!("!{simple}:{}", token(exception.message()))
        }
        RegexError::IndexOutOfBounds(read) => {
            format!(
                "!StringIndexOutOfBoundsException:{}",
                token(&read.string_message())
            )
        }
        other => format!("!froe:{}", token(&other.to_string())),
    }
}

fn attempt(result: Result<String, RegexError>) -> String {
    match result {
        Ok(text) => token(&text),
        Err(error) => failure(&error),
    }
}

fn attempt_units(result: Result<Vec<u16>, RegexError>) -> String {
    match result {
        Ok(units) => token_units(&units),
        Err(error) => failure(&error),
    }
}

/// `String.valueOf(group)`: the units, or `null`.
fn group_text(group: Option<&[u16]>) -> Vec<u16> {
    group.map_or_else(|| "null".encode_utf16().collect(), <[u16]>::to_vec)
}

fn spans(matcher: &Matcher) -> String {
    (0..=matcher.group_count())
        .map(|group| {
            let group = i64::try_from(group).expect("small");
            let start = matcher.start(group).expect("a match");
            if start < 0 {
                "_".to_owned()
            } else {
                format!("{start}-{}", matcher.end(group).expect("a match"))
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn outcome(matcher: &Matcher, result: Result<bool, RegexError>) -> String {
    match result {
        Ok(true) => spans(matcher),
        Ok(false) => "F".to_owned(),
        Err(error) => failure(&error),
    }
}

fn finds(pattern: &Pattern, input: &[u16]) -> String {
    let mut matcher = pattern.matcher(input);
    let mut parts = Vec::new();
    let mut falses = 0;
    while falses < 2 && parts.len() < 42 {
        match matcher.find() {
            Ok(true) => parts.push(spans(&matcher)),
            Ok(false) => {
                parts.push("F".to_owned());
                falses += 1;
            }
            Err(error) => {
                parts.push(failure(&error));
                break;
            }
        }
    }
    parts.join(" ")
}

fn froms(pattern: &Pattern, input: &[u16]) -> String {
    let mut matcher = pattern.matcher(input);
    let length = i64::try_from(input.len()).expect("small");
    [1, length - 1]
        .iter()
        .map(|&start| {
            let result = matcher.find_from(start);
            let first = outcome(&matcher, result);
            let result = matcher.find();
            let second = outcome(&matcher, result);
            format!("{first}/{second}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn named(pattern: &Pattern, input: &[u16], names: &[String]) -> String {
    let mut matcher = pattern.matcher(input);
    let found = match matcher.find() {
        Ok(found) => found,
        Err(error) => return failure(&error),
    };
    let mut parts = vec![if found { "T" } else { "F" }.to_owned()];
    for name in names.iter().map(String::as_str).chain(["zz"]) {
        parts.push(attempt_units((|| {
            let mut units: Vec<u16> = format!(
                "{}:{}:",
                matcher.start_named(name)?,
                matcher.end_named(name)?
            )
            .encode_utf16()
            .collect();
            units.extend(group_text(matcher.group_named(name)?));
            Ok(units)
        })()));
    }
    parts.join(" ")
}

fn fresh(pattern: &Pattern, names: &[String]) -> String {
    let input: Vec<u16> = "ab".encode_utf16().collect();
    let mut matcher = pattern.matcher(&input);
    let beyond = i64::try_from(matcher.group_count()).expect("small") + 1;
    let mut parts = vec![
        attempt(matcher.start(0).map(|start| start.to_string())),
        attempt_units(matcher.group(0).map(group_text)),
        attempt(
            matcher
                .append_replacement(&mut Vec::new(), &[120])
                .map(|()| "ok".to_owned()),
        ),
        attempt(matcher.start_named("zz").map(|start| start.to_string())),
    ];
    for name in names {
        parts.push(attempt(matcher.end_named(name).map(|end| end.to_string())));
    }
    // The generator ignores this find()'s outcome, but for an exception,
    // which ends the row: a search that throws leaves Java's matcher in a
    // state the port does not model (java-regex.md §12).
    if let Err(error) = matcher.find() {
        parts.push(failure(&error));
        return parts.join(" ");
    }
    parts.push(attempt(matcher.start(-1).map(|start| start.to_string())));
    parts.push(attempt(
        matcher.start(beyond).map(|start| start.to_string()),
    ));
    parts.push(attempt(matcher.end(beyond).map(|end| end.to_string())));
    parts.push(attempt_units(matcher.group(beyond).map(group_text)));
    parts.push(attempt(
        matcher.find_from(-1).map(|found| found.to_string()),
    ));
    parts.push(attempt(matcher.find_from(3).map(|found| found.to_string())));
    parts.push(attempt((|| {
        let first = matcher.find_from(2)?;
        let second = matcher.find()?;
        let third = matcher.find()?;
        Ok(format!("{first}:{second}:{third}"))
    })()));
    parts.push(attempt(
        matcher
            .append_replacement(&mut Vec::new(), &[120])
            .map(|()| "ok".to_owned()),
    ));
    parts.join(" ")
}

fn replaced(result: Result<Vec<u16>, RegexError>) -> String {
    match result {
        Ok(units) => escape(&units),
        Err(RegexError::Exception(exception)) => {
            let simple = exception
                .class_name()
                .rsplit('.')
                .next()
                .unwrap_or_default();
            format!(
                "!{simple}:{}",
                escape(&exception.message().encode_utf16().collect::<Vec<_>>())
            )
        }
        Err(RegexError::IndexOutOfBounds(read)) => format!(
            "!StringIndexOutOfBoundsException:{}",
            escape(&read.string_message().encode_utf16().collect::<Vec<_>>())
        ),
        Err(other) => format!("!froe:{other}"),
    }
}

/// The corpus state while reading it.
#[derive(Default)]
struct Corpus {
    inputs: Vec<Vec<u16>>,
    replacements: Vec<Vec<u16>>,
    pattern: Option<(String, Pattern, Vec<String>)>,
    checked: usize,
    mismatches: Vec<String>,
}

impl Corpus {
    fn compare(&mut self, what: &str, expected: &str, actual: &str) {
        self.checked += 1;
        if expected != actual && self.mismatches.len() < 60 {
            let source = self.pattern.as_ref().map_or("", |(source, _, _)| source);
            self.mismatches.push(format!(
                "{source:?} {what}\n   expected {expected}\n   actual   {actual}"
            ));
        }
    }

    fn line(&mut self, fields: &[&str]) {
        match fields {
            ["N", _, input] => self.inputs.push(decode(input)),
            ["R", _, replacement] => self.replacements.push(decode(replacement)),
            ["P", _, source, count, names] => self.start_pattern(source, count, names),
            ["E", _, source, description, index] => self.compile_error(source, description, index),
            ["S", expected] => {
                let (_, pattern, names) = self.pattern.as_ref().expect("a pattern");
                let actual = fresh(pattern, names);
                self.compare("fresh", expected, &actual);
            }
            ["I", input, found, matched, from, name] => {
                let (_, pattern, names) = self.pattern.as_ref().expect("a pattern");
                let units = &self.inputs[input.parse::<usize>().expect("an index")];
                let mut whole = pattern.matcher(units);
                let result = whole.matches();
                let actual = [
                    finds(pattern, units),
                    outcome(&whole, result),
                    froms(pattern, units),
                    named(pattern, units, names),
                ];
                let what = format!("input {}", token_units(units));
                for (expected, actual) in [found, matched, from, name].iter().zip(actual) {
                    self.compare(&what, expected, &actual);
                }
            }
            ["A", input, replacement, all, first] => self.replace(input, replacement, all, first),
            _ => panic!("malformed corpus line {fields:?}"),
        }
    }

    fn start_pattern(&mut self, source: &str, count: &str, names: &str) {
        let source = String::from_utf16(&decode(source)).expect("well-formed");
        let pattern = Pattern::compile(&source).expect("the JVM compiled it");
        let names: Vec<String> = names
            .split(',')
            .filter(|name| !name.is_empty())
            .map(|name| name.split('=').next().unwrap_or_default().to_owned())
            .collect();
        self.pattern = Some((source, pattern, names));
        let (_, pattern, _) = self.pattern.as_ref().expect("set");
        let actual = pattern.group_count().to_string();
        self.compare("groupCount", count, &actual);
    }

    fn compile_error(&mut self, source: &str, description: &str, index: &str) {
        let source = String::from_utf16(&decode(source)).expect("well-formed");
        let actual = match Pattern::compile(&source) {
            Err(RegexError::Syntax(error)) => {
                format!(
                    "{}\t{}",
                    escape(&error.description().encode_utf16().collect::<Vec<_>>()),
                    error.index()
                )
            }
            other => format!("{other:?}"),
        };
        self.compare("compile", &format!("{description}\t{index}"), &actual);
        self.pattern = None;
    }

    fn replace(&mut self, input: &str, replacement: &str, all: &str, first: &str) {
        let (_, pattern, _) = self.pattern.as_ref().expect("a pattern");
        let units = &self.inputs[input.parse::<usize>().expect("an index")];
        let with = &self.replacements[replacement.parse::<usize>().expect("an index")];
        let mut matcher = pattern.matcher(units);
        let actual_all = replaced(matcher.replace_all(with));
        let actual_first = replaced(matcher.replace_first(with));
        let actual_first = if actual_first == actual_all {
            "=".to_owned()
        } else {
            actual_first
        };
        let what = format!("replace {} in {}", escape(with), token_units(units));
        self.compare(&what, all, &actual_all);
        self.compare(&what, first, &actual_first);
    }
}

#[test]
fn a_reused_matcher_answers_as_the_image_jvms() {
    let mut corpus = Corpus::default();
    for line in CORPUS.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        corpus.line(&fields);
    }
    assert!(corpus.checked > 10_000, "{} checks", corpus.checked);
    assert!(
        corpus.mismatches.is_empty(),
        "{} of {} checks differ (first 60):\n{}",
        corpus.mismatches.len(),
        corpus.checked,
        corpus.mismatches.join("\n")
    );
}
