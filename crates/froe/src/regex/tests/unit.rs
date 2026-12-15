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

#[test]
fn grapheme_boundary_repeat_does_not_skip_second_iteration_and_empty_repeat_is_fast() {
    let bg = Pattern::compile(r"a\b{g}{2}b").expect("compiles");
    assert_eq!(bg.matches("ab"), Ok(false));

    let empty = Pattern::compile("(?:){2147483647}").expect("compiles");
    assert_eq!(empty.matches(""), Ok(true));
}

#[test]
fn deep_class_intersection_chains_are_refused_without_stack_overflow() {
    let flat_chain = format!("[a{}]", "&&a".repeat(200));
    assert_eq!(
        Pattern::compile(&flat_chain).err(),
        Some(RegexError::TooComplex(Limit::Nesting))
    );

    let bracketed_chain = format!("[a{}]", "&&[a]".repeat(200));
    assert_eq!(
        Pattern::compile(&bracketed_chain).err(),
        Some(RegexError::TooComplex(Limit::Nesting))
    );
}

#[test]
fn double_append_replacement_returns_error_without_panicking() {
    let pattern = Pattern::compile("a").expect("compiles");
    let text: Vec<u16> = "bab".encode_utf16().collect();
    let replacement: Vec<u16> = "X".encode_utf16().collect();
    let mut matcher = pattern.matcher(&text);
    assert_eq!(matcher.find(), Ok(true));
    let mut output = Vec::new();
    matcher
        .append_replacement(&mut output, &replacement)
        .expect("first append_replacement");
    let err = matcher
        .append_replacement(&mut output, &replacement)
        .expect_err("second append_replacement must fail");
    assert!(matches!(err, RegexError::Exception(_)));
}

#[test]
fn grapheme_boundary_disables_memoization_across_carried_anchor_branches() {
    let pattern = Pattern::compile(r"^a(?:(?=(zb))|(?=()))(?:z|zz)*\b{g}bc$").expect("compiles");
    assert_eq!(pattern.matches("azbc"), Ok(true));
}
