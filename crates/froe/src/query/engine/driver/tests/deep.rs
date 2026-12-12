//! The deepest statements froe answers, end to end on a thread of
//! [`crate::query::STACK_SIZE`] in a debug build: the 3999-operator chains
//! the SQL-2 parser allows (QL §13.5), the deepest parentheses, and the
//! full-text tree at the parser's nesting bound.

use std::fmt::Write as _;

use super::{request, run_with, s1};
use crate::query::language::sql2;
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
    // An even number of `NOT`s, each in its parentheses: as many levels
    // as the parser's stack takes (each spends a parenthesis's share and
    // a `NOT`'s).
    let (parens, nots) = (
        sql2::NESTING.bound(sql2::PARENS),
        sql2::NESTING.bound(sql2::NEGATION_RUN),
    );
    let depth = parens * nots / (parens + nots) / 2 * 2;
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
    let depth = Settings::IMAGE.fulltext_nesting_limit - 1;
    let statement = format!(
        "SELECT [jcr:path] FROM [nt:base] WHERE CONTAINS(*, '{}word{}')",
        "(".repeat(depth),
        ")".repeat(depth)
    );
    let run = run_with(s1(), &request(&statement), &Settings::IMAGE);
    assert_eq!(run.ok(), 0);
}

use crate::query::language::xpath::limits as xpath_limits;

/// `/jcr:root/content/t/*[<terms joined by separator>]`, as `XPath`.
fn xpath(terms: impl Iterator<Item = String>, separator: &str) -> crate::query::QueryRequest {
    let mut request = request(&format!(
        "/jcr:root/content/t/*[{}]",
        terms.collect::<Vec<_>>().join(separator)
    ));
    request.language = crate::query::Language::XPath;
    request
}

// An `XPath` `or` chain of `max_union + 1` terms splits into 1001 union
// members, converts and executes end-to-end on the query thread.
#[test]
fn an_xpath_or_chain_at_max_union_answers() {
    let run = run_with(
        s1(),
        &xpath((0..1001).map(|i| format!("@p{i} = 1")), " or "),
        &Settings::IMAGE,
    );
    assert_eq!(run.ok(), 0);
}

// An `XPath` `and` chain at `CONDITION_DEPTH_LIMIT` operators answers on
// the query thread (1999 operators inside `[…]` plus the path's `and`).
#[test]
fn an_xpath_and_chain_at_the_depth_bound_answers() {
    let terms = xpath_limits::CONDITION_DEPTH_LIMIT;
    let run = run_with(
        s1(),
        &xpath((0..terms).map(|_| "@x = 1".to_owned()), " and "),
        &Settings::IMAGE,
    );
    assert_eq!(run.ok(), 0);
}

// A 10-step nested path union (`/(a|b)` x 10 = 1024 statements / 1023
// unions) converts and answers end-to-end on the query thread.
#[test]
fn a_ten_step_xpath_path_union_answers() {
    let mut r = request(&format!("/jcr:root/content/t{}", "/(a|b)".repeat(10)));
    r.language = crate::query::Language::XPath;
    let run = run_with(s1(), &r, &Settings::IMAGE);
    assert_eq!(run.ok(), 0);
}

// An 8000-level SQL-2 `NOT` run, 8000 SQL-1 parentheses and native
// Lucene parentheses at their nesting bounds answer on the query thread.
#[test]
fn deep_not_sql1_and_native_nesting_answer() {
    let nots = format!(
        "SELECT [jcr:path] FROM [nt:base] WHERE {}[p] = 1",
        "NOT ".repeat(8000)
    );
    assert_eq!(run_with(s1(), &request(&nots), &Settings::IMAGE).ok(), 0);

    let mut sql1 = request(&format!(
        "SELECT * FROM nt:base WHERE {}p = 1{}",
        "(".repeat(8000),
        ")".repeat(8000)
    ));
    sql1.language = crate::query::Language::Sql;
    assert_eq!(run_with(s1(), &sql1, &Settings::IMAGE).ok(), 0);

    let depth = Settings::IMAGE.native_nesting_limit;
    let native = format!(
        "SELECT [jcr:path] FROM [nt:base] WHERE NATIVE('lucene', '{}alpha{}')",
        "(".repeat(depth),
        ")".repeat(depth)
    );
    assert_eq!(run_with(s1(), &request(&native), &Settings::IMAGE).ok(), 0);
}
