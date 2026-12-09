//! `pt/RSLPStemmerBase` — Orengo's "Removedor de Sufixos da Lingua
//! Portuguesa" — and the four stemmers built on it: `PortugueseStemmer`,
//! `PortugueseMinimalStemmer`, `GalicianStemmer` and
//! `GalicianMinimalStemmer`.
//!
//! The rules live in the bundled `portuguese.rslp` and `galician.rslp`
//! ([`resources::bundled`]), parsed once as `RSLPStemmerBase.parse` parses
//! them: lines trimmed, `#` lines and blank lines skipped, a step header
//! and then one rule per line until a line ending in `;`. The four line
//! shapes are Java's regular expressions, implemented here as a small
//! scanner with the same greediness; the parsed steps are pinned against
//! a dump of Java's own parse (`tests/fixtures/lucene-language/stemmers/
//! rslp-*.tsv`).
//!
//! A rule's replacement may be one unit longer than its suffix (`ã` →
//! `ão`), which is why the Portuguese and Galician filters give the
//! stemmer a buffer one unit longer than the term.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use super::buffer::{ends_with_units, fold};
use crate::index::lucene::analysis::language::resources;
use crate::index::lucene::analysis::language::words::{java_trim, read_lines};

/// What keeps a rule from applying although its suffix matches.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Exceptions {
    /// No exceptions.
    None,
    /// `RuleWithSuffixExceptions` (a step of type 0): words *ending* in one
    /// of these are left alone.
    Suffixes(Vec<Vec<u16>>),
    /// `RuleWithSetExceptions` (a step of type 1): exactly these words are
    /// left alone.
    Words(HashSet<Vec<u16>>),
}

/// `RSLPStemmerBase.Rule`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Rule {
    pub(super) suffix: Vec<u16>,
    pub(super) minimum: usize,
    pub(super) replacement: Vec<u16>,
    pub(super) exceptions: Exceptions,
}

impl Rule {
    fn matches(&self, s: &[u16], len: usize) -> bool {
        if len < self.suffix.len() + self.minimum || !ends_with_units(s, len, &self.suffix) {
            return false;
        }
        match &self.exceptions {
            Exceptions::None => true,
            Exceptions::Suffixes(suffixes) => !suffixes
                .iter()
                .any(|suffix| ends_with_units(s, len, suffix)),
            Exceptions::Words(words) => !words.contains(&s[..len]),
        }
    }

    fn replace(&self, s: &mut [u16], len: usize) -> usize {
        let start = len - self.suffix.len();
        s[start..start + self.replacement.len()].copy_from_slice(&self.replacement);
        start + self.replacement.len()
    }
}

/// `RSLPStemmerBase.Step`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub(super) minimum: usize,
    pub(super) suffixes: Option<Vec<Vec<u16>>>,
    pub(super) rules: Vec<Rule>,
}

impl Step {
    /// `Step.apply`: the first matching rule rewrites the end.
    pub(super) fn apply(&self, s: &mut [u16], len: usize) -> usize {
        if len < self.minimum {
            return len;
        }
        if let Some(suffixes) = &self.suffixes
            && !suffixes
                .iter()
                .any(|suffix| ends_with_units(s, len, suffix))
        {
            return len;
        }
        self.rules
            .iter()
            .find(|rule| rule.matches(s, len))
            .map_or(len, |rule| rule.replace(s, len))
    }
}

/// The steps of one rules file, by name.
pub(super) type Steps = HashMap<String, Step>;

static PORTUGUESE: LazyLock<Steps> = LazyLock::new(|| {
    parse(resources::bundled(
        "org/apache/lucene/analysis/pt/portuguese.rslp",
    ))
});

static GALICIAN: LazyLock<Steps> = LazyLock::new(|| {
    parse(resources::bundled(
        "org/apache/lucene/analysis/gl/galician.rslp",
    ))
});

/// The bundled Portuguese steps.
#[cfg(test)]
pub(super) fn portuguese_steps() -> &'static Steps {
    &PORTUGUESE
}

/// The bundled Galician steps.
#[cfg(test)]
pub(super) fn galician_steps() -> &'static Steps {
    &GALICIAN
}

fn step<'a>(steps: &'a Steps, name: &str) -> &'a Step {
    &steps[name]
}

/// `PortugueseMinimalStemmer.stem`: the plural step alone.
pub(super) fn portuguese_minimal(s: &mut [u16], len: usize) -> usize {
    step(&PORTUGUESE, "Plural").apply(s, len)
}

/// `GalicianMinimalStemmer.stem`.
pub(super) fn galician_minimal(s: &mut [u16], len: usize) -> usize {
    step(&GALICIAN, "Plural").apply(s, len)
}

/// `PortugueseStemmer.stem`. The buffer must hold one unit past `len`.
pub(super) fn portuguese(s: &mut [u16], len: usize) -> usize {
    let steps = &*PORTUGUESE;
    let mut len = step(steps, "Plural").apply(s, len);
    for name in ["Adverb", "Feminine", "Augmentative"] {
        len = step(steps, name).apply(s, len);
    }
    let before = len;
    len = step(steps, "Noun").apply(s, len);
    if len == before {
        len = step(steps, "Verb").apply(s, len);
        if len == before {
            len = step(steps, "Vowel").apply(s, len);
        }
    }
    fold(s, len, |character| match character {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => Some('a'),
        'ç' => Some('c'),
        'è' | 'é' | 'ê' | 'ë' => Some('e'),
        'ì' | 'í' | 'î' | 'ï' => Some('i'),
        'ñ' => Some('n'),
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => Some('o'),
        'ù' | 'ú' | 'û' | 'ü' => Some('u'),
        'ý' | 'ÿ' => Some('y'),
        _ => None,
    });
    len
}

/// `GalicianStemmer.stem`. The buffer must hold one unit past `len`.
pub(super) fn galician(s: &mut [u16], len: usize) -> usize {
    let steps = &*GALICIAN;
    let mut len = len;
    for name in ["Plural", "Unification", "Adverb"] {
        len = step(steps, name).apply(s, len);
    }
    loop {
        let before = len;
        len = step(steps, "Augmentative").apply(s, len);
        if len == before {
            break;
        }
    }
    let before = len;
    len = step(steps, "Noun").apply(s, len);
    if len == before {
        len = step(steps, "Verb").apply(s, len);
    }
    len = step(steps, "Vowel").apply(s, len);
    fold(s, len, |character| match character {
        'á' => Some('a'),
        'é' | 'ê' => Some('e'),
        'í' => Some('i'),
        'ó' => Some('o'),
        'ú' => Some('u'),
        _ => None,
    });
    len
}

/// `RSLPStemmerBase.parse` over a bundled file. The files are fixed data,
/// so a line Java would refuse is a defect of this port: it panics.
pub(super) fn parse(bytes: &[u8]) -> Steps {
    let text = std::str::from_utf8(bytes).expect("the bundled rules are UTF-8");
    let mut lines = read_lines(text)
        .into_iter()
        .map(java_trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let mut steps = HashMap::new();
    while let Some(header) = lines.next() {
        let (name, minimum, kind, suffixes) = parse_header(header);
        let mut rules = Vec::new();
        for line in lines.by_ref() {
            rules.push(parse_rule(line, kind));
            if line.ends_with(';') {
                break;
            }
        }
        let minimum = if minimum == 0 {
            rules
                .iter()
                .map(|rule| rule.minimum + rule.suffix.len())
                .min()
                .unwrap_or(usize::MAX)
        } else {
            minimum
        };
        steps.insert(
            name,
            Step {
                minimum,
                suffixes,
                rules,
            },
        );
    }
    steps
}

/// A cursor over one line, for the shapes of Java's four patterns.
struct Scanner<'a> {
    rest: &'a str,
}

impl<'a> Scanner<'a> {
    fn eat(&mut self, expected: char) -> bool {
        match self.rest.strip_prefix(expected) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, expected: char) {
        assert!(
            self.eat(expected),
            "expected {expected:?} at {:?}",
            self.rest
        );
    }

    /// `\s*`.
    fn whitespace(&mut self) {
        self.rest = self.rest.trim_start_matches(is_regex_space);
    }

    /// `"([^"]*)"`.
    fn quoted(&mut self) -> &'a str {
        self.expect('"');
        let end = self.rest.find('"').expect("a closing quote");
        let quoted = &self.rest[..end];
        self.rest = &self.rest[end + 1..];
        quoted
    }

    /// `([0-9]+)`.
    fn number(&mut self) -> usize {
        let end = self
            .rest
            .find(|character: char| !character.is_ascii_digit())
            .unwrap_or(self.rest.len());
        let number = self.rest[..end].parse().expect("digits");
        self.rest = &self.rest[end..];
        number
    }

    /// `(,|(\}\s*;))$` — a rule line's end.
    fn rule_end(&mut self) {
        if self.eat(',') {
            assert!(self.rest.is_empty(), "trailing {:?}", self.rest);
            return;
        }
        self.expect('}');
        self.whitespace();
        assert_eq!(self.rest, ";", "a step's last rule ends in `}};`");
    }
}

/// `\s` without flags: ASCII whitespace.
fn is_regex_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

/// The step header: `{ "Name", min, type, {suffixes},`.
fn parse_header(line: &str) -> (String, usize, u8, Option<Vec<Vec<u16>>>) {
    let mut scanner = Scanner { rest: line };
    scanner.expect('{');
    scanner.whitespace();
    let name = scanner.quoted().to_owned();
    scanner.expect(',');
    scanner.whitespace();
    let minimum = scanner.number();
    scanner.expect(',');
    scanner.whitespace();
    let kind = if scanner.eat('0') {
        0
    } else {
        scanner.expect('1');
        1
    };
    scanner.expect(',');
    scanner.whitespace();
    scanner.expect('{');
    // `\{(.*)\},\s*$`, greedy: the list runs to the last `},`.
    let rest = scanner.rest.trim_end_matches(is_regex_space);
    let list = rest.strip_suffix("},").expect("a header ends in `},`");
    (name, minimum, kind, parse_list(list))
}

/// One rule line, in whichever of the three shapes it has.
fn parse_rule(line: &str, kind: u8) -> Rule {
    let mut scanner = Scanner { rest: line };
    scanner.expect('{');
    scanner.whitespace();
    let suffix = units(scanner.quoted());
    scanner.expect(',');
    scanner.whitespace();
    let minimum = scanner.number();
    let mut rule = Rule {
        suffix,
        minimum,
        replacement: Vec::new(),
        exceptions: Exceptions::None,
    };
    scanner.whitespace();
    if scanner.eat('}') {
        // `{"suffix", min}`.
        scanner.whitespace();
        scanner.rule_end();
        return rule;
    }
    scanner.expect(',');
    scanner.whitespace();
    rule.replacement = units(scanner.quoted());
    if scanner.eat('}') {
        // `{"suffix", min, "replacement"}`.
        scanner.whitespace();
        scanner.rule_end();
        return rule;
    }
    scanner.expect(',');
    scanner.whitespace();
    scanner.expect('{');
    let (list, tail) = split_exception_list(scanner.rest);
    let mut tail = Scanner { rest: tail };
    tail.rule_end();
    let words = parse_list(list).expect("an exception rule lists exceptions");
    rule.exceptions = if kind == 0 {
        Exceptions::Suffixes(words)
    } else {
        Exceptions::Words(words.into_iter().collect())
    };
    rule
}

/// `(.*)\}\s*\}\s*` before the rule's end, greedy: the list runs to the
/// last `}` that two closing braces and an end can follow.
fn split_exception_list(rest: &str) -> (&str, &str) {
    for (at, _) in rest.rmatch_indices('}') {
        let after = rest[at + 1..].trim_start_matches(is_regex_space);
        if let Some(end) = after.strip_prefix('}') {
            let end = end.trim_start_matches(is_regex_space);
            let closes = end == ","
                || end
                    .strip_prefix('}')
                    .is_some_and(|semicolon| semicolon.trim_start_matches(is_regex_space) == ";");
            if closes {
                return (&rest[..at], end);
            }
        }
    }
    panic!("no closing braces in {rest:?}");
}

/// `parseList`: `None` for an empty list, else the items split at commas
/// (trailing empty items dropped, as `String.split` drops them), each
/// trimmed and stripped of its first and last character — the quotes.
fn parse_list(list: &str) -> Option<Vec<Vec<u16>>> {
    if list.is_empty() {
        return None;
    }
    let mut items: Vec<&str> = list.split(',').collect();
    while items.last().is_some_and(|item| item.is_empty()) {
        items.pop();
    }
    Some(
        items
            .into_iter()
            .map(|item| {
                let item = java_trim(item);
                let inner = &item[item.char_indices().nth(1).map_or(item.len(), |(at, _)| at)
                    ..item.char_indices().last().map_or(0, |(at, _)| at)];
                units(inner)
            })
            .collect(),
    )
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
