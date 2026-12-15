use std::fmt::Write as _;
use std::time::{Duration, Instant};

use super::super::convert;
use crate::query::model::settings::Settings;

#[test]
fn deeply_nested_alternating_rhs_and_or_renders_promptly() {
    let levels = 100;
    let mut inner = String::new();
    for i in 0..levels {
        if i > 0 {
            inner.push('(');
        }
        let _ = write!(inner, "p{i}=1 and (q{i}=1 or ");
    }
    inner.push_str("r=1");
    for i in (0..levels).rev() {
        inner.push(')');
        if i > 0 {
            inner.push(')');
        }
    }
    // Wrap in `not(...)` so `optimise` keeps the alternating `and`/`or` tree
    // intact instead of splitting it into a union, exercising
    // `condition_text_after_left` across all 100 RHS `and` nodes.
    let query = format!("//*[not({inner})]");

    let start = Instant::now();
    let converted = convert(&query, &Settings::IMAGE).expect("100-level XPath converts");
    let elapsed = start.elapsed();
    let sql = String::from_utf16(&converted).expect("valid UTF-16 SQL-2");

    assert!(
        elapsed < Duration::from_secs(1),
        "rendering took {elapsed:?}, expected well under 1s"
    );
    assert!(sql.contains("not([p0] = 1 and ([q0] = 1 or [p1] = 1 and ([q1] = 1"));
    assert!(sql.contains("[r] = 1"));
}
