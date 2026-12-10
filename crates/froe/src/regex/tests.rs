//! The conformance corpus of `docs/analysis/java-regex.md` §11, and the
//! refusal bounds of §9.
//!
//! `corpus.tsv` is §11.2 verbatim (SHA-256
//! `d7c6e1fcf3e5009a61355457d33ea519f325e69db97c354b58c56c940911a89e`, as
//! §11.1 records): 524 cases whose expectations the pinned image's own JVM
//! (Temurin 21.0.10) confirmed. Every case runs; none is skipped.

use super::matcher::{Operation, run};
use super::{Limit, Limits, Pattern, RegexError};

const CORPUS: &str = include_str!("corpus.tsv");

/// Decodes the corpus notation: `«HEX»` is U+HEX, and a surrogate value is
/// a lone code unit (only the `lone-` cases use one).
fn decode_units(text: &str) -> Vec<u16> {
    let mut units = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('«') {
        units.extend(rest[..open].encode_utf16());
        let after = &rest[open + '«'.len_utf8()..];
        let close = after.find('»').expect("an escape is closed");
        let point = u32::from_str_radix(&after[..close], 16).expect("an escape is hexadecimal");
        match char::from_u32(point) {
            Some(character) => units.extend(character.encode_utf16(&mut [0; 2]).iter()),
            None => units.push(u16::try_from(point).expect("a surrogate is one unit")),
        }
        rest = &after[close + '»'.len_utf8()..];
    }
    units.extend(rest.encode_utf16());
    units
}

/// Java's outcome in the corpus vocabulary.
fn verdict(pattern: &str, input: &[u16], operation: Operation) -> String {
    let compiled = match Pattern::compile(pattern) {
        Ok(compiled) => compiled,
        Err(RegexError::Syntax(_)) => return "error".to_owned(),
        Err(other) => return format!("compile failed: {other}"),
    };
    match run(&compiled.program, input, operation, Limits::DEFAULT) {
        Ok(matched) => matched.to_string(),
        Err(RegexError::IndexOutOfBounds(_)) => "exception".to_owned(),
        Err(other) => format!("match failed: {other}"),
    }
}

#[test]
fn every_corpus_case_gets_the_image_jvms_verdict() {
    let mut cases = 0;
    let mut mismatches = Vec::new();
    for line in CORPUS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<&str> = line.split('\t').collect();
        let [identifier, operation, pattern, input, expected] = fields[..] else {
            panic!("malformed corpus line {line:?}");
        };
        let operation = match operation {
            "m" => Operation::Matches,
            "f" => Operation::Find,
            other => panic!("unknown operation {other:?} in {identifier}"),
        };
        let pattern =
            String::from_utf16(&decode_units(pattern)).expect("corpus patterns are well-formed");
        let actual = verdict(&pattern, &decode_units(input), operation);
        if actual != expected {
            mismatches.push(format!(
                "{identifier}: {pattern:?} expected {expected}, got {actual}"
            ));
        }
        cases += 1;
    }
    assert_eq!(cases, 524, "the corpus has 524 cases");
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

#[test]
fn public_entry_points_take_rust_strings() {
    let pattern = Pattern::compile("[a-z]+\\d").expect("valid");
    assert_eq!(pattern.as_str(), "[a-z]+\\d");
    assert_eq!(pattern.matches("abc1"), Ok(true));
    assert_eq!(pattern.matches("xabc1y"), Ok(false));
    assert_eq!(pattern.find("xabc1y"), Ok(true));
}

#[test]
fn syntax_errors_carry_javas_description_and_index() {
    let Err(RegexError::Syntax(error)) = Pattern::compile("a{3,2}") else {
        panic!("a decreasing counted closure is a syntax error");
    };
    assert_eq!(error.description(), "Illegal repetition range");
    assert_eq!(error.pattern(), "a{3,2}");
    assert_eq!(error.index(), 5);
}

/// Limits that only bound the recursion depth.
fn with_depth(depth: usize) -> Limits {
    Limits {
        depth,
        ..Limits::DEFAULT
    }
}

fn matches_within(pattern: &str, input: &str, limits: Limits) -> Result<bool, RegexError> {
    let compiled = Pattern::compile_within(pattern, limits)?;
    compiled.run(input, Operation::Matches, limits)
}

#[test]
fn backtracking_work_is_not_bounded() {
    // The image's JDK (21.0.10) answers `false` for `.*a.*a.*a.*b` on 100
    // `a`s in 0.3 s. There is no work bound: the port does the JDK's work,
    // however much (`java-regex.md` §9).
    let pattern = Pattern::compile(".*a.*a.*a.*b").expect("valid");
    assert_eq!(pattern.matches(&"a".repeat(100)), Ok(false));
}

/// The case the former work bound refused: about 10 000 million node calls
/// and scanned positions. The image's JDK answers `false` after 129 s;
/// run with `--release --ignored` (about a minute).
#[test]
#[ignore = "about a minute in a release build"]
fn work_past_the_former_bound_is_computed() {
    let pattern = Pattern::compile(".*a.*a.*a.*b").expect("valid");
    assert_eq!(pattern.matches(&"a".repeat(600)), Ok(false));
}

#[test]
fn depth_bound_is_exact() {
    // Four chained `.` nodes and the end node: five nested calls.
    assert_eq!(matches_within("....", "abcd", with_depth(5)), Ok(true));
    assert_eq!(
        matches_within("....", "abcd", with_depth(4)),
        Err(RegexError::TooComplex(Limit::Depth))
    );
}

#[test]
fn deep_alternation_loops_are_refused_by_default() {
    // `(a|b)*` recurses six node calls per character (§9): the image's JVM
    // overflowed near 1 664 characters; froe refuses far below that.
    let pattern = Pattern::compile("(a|b)*").expect("valid");
    assert_eq!(pattern.matches(&"ab".repeat(80)), Ok(true));
    assert_eq!(
        pattern.matches(&"ab".repeat(100)),
        Err(RegexError::TooComplex(Limit::Depth))
    );
}

#[test]
fn shapes_that_do_not_recurse_per_character_are_not_refused() {
    let long = "ab".repeat(50_000);
    assert_eq!(
        Pattern::compile("[ab]*").expect("valid").matches(&long),
        Ok(true)
    );
    assert_eq!(
        Pattern::compile("(ab)*").expect("valid").matches(&long),
        Ok(true)
    );
    assert_eq!(
        Pattern::compile(".*b").expect("valid").matches(&long),
        Ok(true)
    );
}

#[test]
fn nesting_bound_is_exact() {
    let nested = |depth: usize| format!("{}a{}", "(".repeat(depth), ")".repeat(depth));
    assert!(Pattern::compile(&nested(Limit::MAX_NESTING)).is_ok());
    assert_eq!(
        Pattern::compile(&nested(Limit::MAX_NESTING + 1)).map(|_| ()),
        Err(RegexError::TooComplex(Limit::Nesting))
    );
    let classes = |depth: usize| format!("{}a{}", "[".repeat(depth), "]".repeat(depth));
    assert!(Pattern::compile(&classes(Limit::MAX_NESTING)).is_ok());
    assert_eq!(
        Pattern::compile(&classes(Limit::MAX_NESTING + 1)).map(|_| ()),
        Err(RegexError::TooComplex(Limit::Nesting))
    );
}

#[test]
fn recursion_at_the_depth_bound_fits_a_two_mebibyte_stack() {
    // The bound, not the stack, must stop a deep match, even in a debug
    // build on a thread with the test harness's default 2 MiB stack. These
    // shapes reach the bound through every recursive node kind.
    let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(|| {
        [
            ("(a|b)*", "a".repeat(400)),
            ("(?:a*b)*c?", "ab".repeat(400)),
            ("(?:(?:a|b)(?=.)){1,600}x?", "ab".repeat(400)),
            ("(\\w)(?:\\1|x)*", "a".repeat(1_200)),
            ("(?:a|b)*?c", "a".repeat(1_200)),
            ("(?c)(?:\\X\\b{g}\u{e9})*", "\u{e9}".repeat(1_200)),
        ]
        .iter()
        .map(|(pattern, input)| {
            Pattern::compile(pattern)
                .map_err(|error| format!("{pattern}: {error}"))?
                .matches(input)
                .map_err(|error| format!("{pattern}: {error}"))
        })
        .collect::<Vec<Result<bool, String>>>()
    });
    let outcomes = worker
        .expect("thread starts")
        .join()
        .expect("no stack overflow");
    for outcome in outcomes {
        let message = outcome.expect_err("every shape reaches the bound");
        assert!(
            message.ends_with(&RegexError::TooComplex(Limit::Depth).to_string()),
            "{message}"
        );
    }
}
