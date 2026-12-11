//! Replays `tests/fixtures/java-regex-matcher/java-regex-matcher.tsv`, the
//! `Matcher` API on a reused matcher, recorded by `MatcherVectors.java` in
//! the pinned image (spec §10). Each line is rebuilt the way the generator
//! built it and compared as text.

use std::fmt::Write as _;

use crate::regex::{Matcher, Pattern, RegexError};

use super::probe::spans;

const VECTORS: &str =
    include_str!("../../../tests/fixtures/java-regex-matcher/java-regex-matcher.tsv");

/// `«XXXX»` for every unit outside printable ASCII.
fn esc(units: &[u16]) -> String {
    let mut text = String::new();
    for &unit in units {
        if (0x20..=0x7E).contains(&unit) {
            text.push(char::from(unit as u8));
        } else {
            let _ = write!(text, "«{unit:04X}»");
        }
    }
    text
}

fn esc_text(text: &str) -> String {
    esc(&text.encode_utf16().collect::<Vec<_>>())
}

fn unesc(field: &str) -> Vec<u16> {
    let mut units = Vec::new();
    let mut rest = field;
    while let Some(open) = rest.find('«') {
        units.extend(rest[..open].encode_utf16());
        let after = &rest[open + '«'.len_utf8()..];
        let close = after.find('»').expect("a closing »");
        units.push(u16::from_str_radix(&after[..close], 16).expect("hex unit"));
        rest = &after[close + '»'.len_utf8()..];
    }
    units.extend(rest.encode_utf16());
    units
}

/// `esc`, then spaces as `~` (and `~` escaped).
fn token(units: &[u16]) -> String {
    esc(units).replace('~', "«007E»").replace(' ', "~")
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn simple_name(error: &RegexError) -> (String, String) {
    match error {
        RegexError::Exception(exception) => {
            let class = exception.class_name();
            let simple = class.rsplit('.').next().unwrap_or(class);
            (simple.to_owned(), exception.message().to_owned())
        }
        RegexError::IndexOutOfBounds(read) => (
            "StringIndexOutOfBoundsException".to_owned(),
            read.string_message(),
        ),
        other => ("Refused".to_owned(), other.to_string()),
    }
}

fn failure(error: &RegexError) -> String {
    let (class, message) = simple_name(error);
    format!("!{class}:{}", token(&units(&message)))
}

fn attempt(run: impl FnOnce() -> Result<String, RegexError>) -> String {
    attempt_units(|| run().map(|text| units(&text)))
}

fn attempt_units(run: impl FnOnce() -> Result<Vec<u16>, RegexError>) -> String {
    match run() {
        Ok(text) => token(&text),
        Err(error) => failure(&error),
    }
}

/// `String.valueOf(group)`: the text, or `null`.
fn group_text(group: Option<Vec<u16>>) -> Vec<u16> {
    group.unwrap_or_else(|| units("null"))
}

fn group_value(matcher: &Matcher, group: i64) -> Result<Vec<u16>, RegexError> {
    matcher.group(group).map(group_text)
}

fn fresh(pattern: &Pattern, names: &[(String, usize)]) -> String {
    let ab: Vec<u16> = "ab".encode_utf16().collect();
    let mut matcher = pattern.matcher(&ab);
    let mut parts = vec![
        attempt(|| matcher.start(0).map(|start| start.to_string())),
        attempt_units(|| group_value(&matcher, 0)),
        attempt(|| {
            matcher
                .append_replacement(&mut Vec::new(), &[u16::from(b'x')])
                .map(|()| "ok".to_owned())
        }),
        attempt(|| matcher.start_named("zz").map(|start| start.to_string())),
    ];
    for (name, _) in names {
        parts.push(attempt(|| {
            matcher.end_named(name).map(|end| end.to_string())
        }));
    }
    if let Err(error) = matcher.find() {
        parts.push(failure(&error));
        return parts.join(" ");
    }
    let beyond = matcher.group_count() as i64 + 1;
    parts.push(attempt(|| matcher.start(-1).map(|start| start.to_string())));
    parts.push(attempt(|| {
        matcher.start(beyond).map(|start| start.to_string())
    }));
    parts.push(attempt(|| matcher.end(beyond).map(|end| end.to_string())));
    parts.push(attempt_units(|| group_value(&matcher, beyond)));
    parts.push(attempt(|| {
        matcher.find_from(-1).map(|found| found.to_string())
    }));
    parts.push(attempt(|| {
        matcher.find_from(3).map(|found| found.to_string())
    }));
    parts.push(attempt(|| {
        let first = matcher.find_from(2)?;
        let second = matcher.find()?;
        let third = matcher.find()?;
        Ok(format!("{first}:{second}:{third}"))
    }));
    parts.push(attempt(|| {
        matcher
            .append_replacement(&mut Vec::new(), &[u16::from(b'x')])
            .map(|()| "ok".to_owned())
    }));
    parts.join(" ")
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

fn whole(pattern: &Pattern, input: &[u16]) -> String {
    let mut matcher = pattern.matcher(input);
    match matcher.matches() {
        Ok(true) => spans(&matcher),
        Ok(false) => "F".to_owned(),
        Err(error) => failure(&error),
    }
}

fn found(
    matcher: &mut Matcher,
    search: impl FnOnce(&mut Matcher) -> Result<bool, RegexError>,
) -> String {
    match search(matcher) {
        Ok(true) => spans(matcher),
        Ok(false) => "F".to_owned(),
        Err(error) => failure(&error),
    }
}

fn froms(pattern: &Pattern, input: &[u16]) -> String {
    let mut matcher = pattern.matcher(input);
    let length = input.len() as i64;
    let mut parts = Vec::new();
    for start in [1, length - 1] {
        let first = found(&mut matcher, |matcher| matcher.find_from(start));
        let second = found(&mut matcher, Matcher::find);
        parts.push(format!("{first}/{second}"));
    }
    parts.join(" ")
}

fn named(pattern: &Pattern, input: &[u16], names: &[(String, usize)]) -> String {
    let mut matcher = pattern.matcher(input);
    let found = match matcher.find() {
        Ok(found) => found,
        Err(error) => return failure(&error),
    };
    let mut all: Vec<&str> = names.iter().map(|(name, _)| name.as_str()).collect();
    all.push("zz");
    let parts: Vec<String> = all
        .iter()
        .map(|name| {
            attempt_units(|| {
                let start = matcher.start_named(name)?;
                let end = matcher.end_named(name)?;
                let group = matcher.group_named(name)?;
                let mut text = units(&format!("{start}:{end}:"));
                text.extend(group_text(group));
                Ok(text)
            })
        })
        .collect();
    format!("{} {}", if found { "T" } else { "F" }, parts.join(" "))
}

fn replace(pattern: &Pattern, input: &[u16], replacement: &[u16], every: bool) -> String {
    let mut matcher = pattern.matcher(input);
    let result = if every {
        matcher.replace_all(replacement)
    } else {
        matcher.replace_first(replacement)
    };
    match result {
        Ok(units) => esc(&units),
        Err(error) => {
            let (class, message) = simple_name(&error);
            format!("!{class}:{}", esc_text(&message))
        }
    }
}

/// Rebuilds the line after a pattern's `P` line, or `None` for a line the
/// replay does not rebuild.
struct Replayer {
    inputs: Vec<Vec<u16>>,
    replacements: Vec<Vec<u16>>,
    pattern: Option<(Pattern, Vec<(String, usize)>)>,
}

impl Replayer {
    fn rebuild(&mut self, fields: &[&str]) -> Option<String> {
        let kind = fields[0];
        match kind {
            "N" => {
                self.inputs
                    .push(unesc(fields.get(2).copied().unwrap_or("")));
                None
            }
            "R" => {
                self.replacements
                    .push(unesc(fields.get(2).copied().unwrap_or("")));
                None
            }
            "E" | "P" => Some(self.compile(fields)),
            "S" => {
                let (pattern, names) = self.pattern.as_ref()?;
                Some(format!("S\t{}", fresh(pattern, names)))
            }
            "I" => {
                let (pattern, names) = self.pattern.as_ref()?;
                let index: usize = fields[1].parse().expect("an input index");
                let input = &self.inputs[index];
                Some(format!(
                    "I\t{index}\t{}\t{}\t{}\t{}",
                    finds(pattern, input),
                    whole(pattern, input),
                    froms(pattern, input),
                    named(pattern, input, names)
                ))
            }
            "A" => {
                let (pattern, _) = self.pattern.as_ref()?;
                let index: usize = fields[1].parse().expect("an input index");
                let chosen: usize = fields[2].parse().expect("a replacement index");
                let input = &self.inputs[index];
                let replacement = &self.replacements[chosen];
                let all = replace(pattern, input, replacement, true);
                let first = replace(pattern, input, replacement, false);
                let first = if first == all { "=".to_owned() } else { first };
                Some(format!("A\t{index}\t{chosen}\t{all}\t{first}"))
            }
            _ => None,
        }
    }

    fn compile(&mut self, fields: &[&str]) -> String {
        let id = fields[1];
        let source =
            String::from_utf16(&unesc(fields[2])).expect("matcher-vector patterns are valid text");
        self.pattern = None;
        match Pattern::compile(&source) {
            Ok(pattern) => {
                let names = pattern.named_groups();
                let name_field: Vec<String> = names
                    .iter()
                    .map(|(name, group)| format!("{name}={group}"))
                    .collect();
                let line = format!(
                    "P\t{id}\t{}\t{}\t{}",
                    esc_text(&source),
                    pattern.group_count(),
                    name_field.join(",")
                );
                self.pattern = Some((pattern, names));
                line
            }
            Err(RegexError::Syntax(error)) => format!(
                "E\t{id}\t{}\t{}\t{}",
                esc_text(&source),
                esc_text(error.description()),
                error.index()
            ),
            Err(other) => format!("E\t{id}\t{}\t{other}", esc_text(&source)),
        }
    }
}

#[test]
fn matcher_api_agrees_with_the_jdk() {
    let mut replayer = Replayer {
        inputs: Vec::new(),
        replacements: Vec::new(),
        pattern: None,
    };
    let mut compared = 0;
    let mut divergences = Vec::new();
    for (number, line) in VECTORS.lines().enumerate() {
        if line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let Some(rebuilt) = replayer.rebuild(&fields) else {
            continue;
        };
        compared += 1;
        if rebuilt != line {
            divergences.push(format!(
                "line {}:\n  java {line}\n  froe {rebuilt}",
                number + 1
            ));
        }
    }
    assert!(compared > 18_000, "{compared} lines compared");
    assert!(
        divergences.is_empty(),
        "{} of {compared} lines diverge:\n{}",
        divergences.len(),
        divergences
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
