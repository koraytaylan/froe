//! The deepest statements froe answers, end to end on a thread of
//! [`crate::query::STACK_SIZE`] in a debug build: the 3999-operator chains
//! the SQL-2 parser allows (QL §13.5), the deepest parentheses, and the
//! full-text tree at the parser's nesting bound.

use std::fmt::Write as _;

use super::{request, run_with, s1};
use crate::query::model::settings::Settings;

/// `[p0] = 1 <operator> [p1] = 1 …`: `operators` operators over distinct
/// properties.
fn chain(operator: &str, operators: usize) -> String {
    let mut statement = String::from("SELECT [jcr:path] FROM [nt:base] WHERE [p0] = 1");
    for property in 1..=operators {
        write!(statement, " {operator} [p{property}] = 1").expect("a string");
    }
    statement
}

// The longest `OR` chain: 3999 operators over distinct properties make a
// 4000-member union alternative, which the image answered (QL §13.5).
#[test]
#[ignore = "slow: the union of 4000 queries takes about 90 s in a debug build"]
fn a_3999_operator_or_chain_answers() {
    let run = run_with(s1(), &request(&chain("OR", 3999)), &Settings::IMAGE);
    assert_eq!(run.ok(), 0);
}

// The longest `AND` chain, a 3999-deep tree.
#[test]
fn a_3999_operator_and_chain_answers() {
    let run = run_with(s1(), &request(&chain("AND", 3999)), &Settings::IMAGE);
    assert_eq!(run.ok(), 0);
}

// Parentheses and `NOT`s at the parser's bound.
#[test]
fn the_deepest_parentheses_answer() {
    // An even number of `NOT`s, each in its parentheses.
    let depth = Settings::IMAGE.nesting_depth_limit - 2;
    let statement = format!(
        "SELECT [jcr:path] FROM [nt:base] WHERE {}[p] = 1{}",
        "(NOT ".repeat(depth),
        ")".repeat(depth)
    );
    let run = run_with(s1(), &request(&statement), &Settings::IMAGE);
    assert_eq!(run.ok(), 0);
}

// A full-text expression nested to the parser's bound: the parser, the
// engine and the evaluator all recurse over it.
#[test]
fn a_full_text_tree_at_the_nesting_bound_answers() {
    let depth = Settings::IMAGE.nesting_depth_limit - 1;
    let statement = format!(
        "SELECT [jcr:path] FROM [nt:base] WHERE CONTAINS(*, '{}word{}')",
        "(".repeat(depth),
        ")".repeat(depth)
    );
    let run = run_with(s1(), &request(&statement), &Settings::IMAGE);
    assert_eq!(run.ok(), 0);
}
