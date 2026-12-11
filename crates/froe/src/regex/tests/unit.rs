//! froe's own decisions, which no JDK vector pins: the refusal bounds
//! (spec §9), the error texts callers surface, and the shapes that must
//! answer at any length.

use crate::regex::{Limit, Pattern, RegexError};

#[test]
fn nesting_past_the_bound_is_refused() {
    let within = format!("{}a{}", "(".repeat(100), ")".repeat(100));
    assert!(Pattern::compile(&within).is_ok());
    let beyond = format!("{}a{}", "(".repeat(101), ")".repeat(101));
    assert_eq!(
        Pattern::compile(&beyond).err(),
        Some(RegexError::TooComplex(Limit::Nesting))
    );
    let classes = format!("{}a{}", "[".repeat(101), "]".repeat(101));
    assert_eq!(
        Pattern::compile(&classes).err(),
        Some(RegexError::TooComplex(Limit::Nesting))
    );
}

#[test]
fn deep_backtracking_paths_are_refused() {
    let pattern = Pattern::compile("(a|b)*").expect("compiles");
    assert_eq!(pattern.matches(&"a".repeat(100)), Ok(true));
    assert_eq!(
        pattern.matches(&"a".repeat(3000)),
        Err(RegexError::TooComplex(Limit::Depth))
    );
}

#[test]
fn iterative_shapes_answer_at_any_length() {
    let long = "ab".repeat(500_000);
    for source in [".*", "[ab]*", "(ab)*", "(?:ab)+", "[a-z]+", "\\w*b"] {
        let pattern = Pattern::compile(source).expect("compiles");
        assert_eq!(pattern.matches(&long), Ok(true), "{source}");
    }
    let digits = Pattern::compile("\\d{4}").expect("compiles");
    assert_eq!(
        digits.find(&format!("{}1234", "x".repeat(1_000_000))),
        Ok(true)
    );
}

#[test]
fn work_alone_is_never_refused() {
    let pattern = Pattern::compile(".*a.*a.*a.*b").expect("compiles");
    assert_eq!(pattern.matches(&"a".repeat(80)), Ok(false));
    let pattern = Pattern::compile("(a|aa)+b").expect("compiles");
    assert_eq!(pattern.find(&"a".repeat(200)), Ok(false));
}

#[test]
fn syntax_errors_display_as_get_message() {
    let error = Pattern::compile("a(").expect_err("unclosed");
    assert_eq!(error.to_string(), "Unclosed group near index 2\na(");
    let error = Pattern::compile("x**").expect_err("dangling");
    assert_eq!(
        error.to_string(),
        "Dangling meta character '*' near index 2\nx**\n  ^"
    );
}
