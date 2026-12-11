//! Replays `corpus.tsv`: black-box verdicts recorded from the pinned JDK
//! (`m` = `matches()`, `f` = `find()`; `true`, `false`, `error` for a
//! `PatternSyntaxException`, `exception` for another throw). `«HEX»`
//! stands for U+HEX.

use crate::regex::{Pattern, RegexError};

/// The committed corpus; provenance.md records its SHA-256.
const CORPUS: &str = include_str!("../corpus.tsv");

fn unescape(field: &str) -> Vec<u16> {
    let mut units = Vec::new();
    let mut rest = field;
    while let Some(open) = rest.find('«') {
        units.extend(rest[..open].encode_utf16());
        let after = &rest[open + '«'.len_utf8()..];
        let close = after.find('»').expect("a closing »");
        let point = u32::from_str_radix(&after[..close], 16).expect("hex");
        crate::java::unicode::push_utf16(&mut units, point);
        rest = &after[close + '»'.len_utf8()..];
    }
    units.extend(rest.encode_utf16());
    units
}

fn verdict(op: &str, pattern: &str, input: &[u16]) -> &'static str {
    let pattern = match Pattern::compile(pattern) {
        Ok(pattern) => pattern,
        Err(RegexError::Syntax(_)) => return "error",
        Err(_) => return "exception",
    };
    let mut matcher = pattern.matcher(input);
    let result = if op == "m" {
        matcher.matches()
    } else {
        matcher.find()
    };
    match result {
        Ok(true) => "true",
        Ok(false) => "false",
        Err(RegexError::TooComplex(_)) => "refused",
        Err(_) => "exception",
    }
}

#[test]
fn black_box_corpus_agrees_with_the_jdk() {
    let mut divergences = Vec::new();
    let mut compared = 0;
    for line in CORPUS.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [id, op, pattern, input, expected] = fields[..] else {
            panic!("a corpus row has five fields: {line:?}");
        };
        let pattern =
            String::from_utf16(&unescape(pattern)).expect("corpus patterns are valid text");
        let actual = verdict(op, &pattern, &unescape(input));
        compared += 1;
        if actual != expected {
            divergences.push(format!(
                "{id}: {op} {pattern:?} expected {expected}, got {actual}"
            ));
        }
    }
    assert_eq!(compared, 524);
    assert!(divergences.is_empty(), "{}", divergences.join("\n"));
}
