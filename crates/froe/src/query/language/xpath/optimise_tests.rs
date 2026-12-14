use std::collections::HashSet;

use super::super::parser::Converter;
use super::super::render::{Expr, Expression, Kind, Selector, Selectors};
use super::super::tokenizer::{PARSE_EXCEPTION, units};
use super::super::{Limits, convert, convert_with};
use super::optimize_expression;
use crate::query::QueryError;
use crate::query::language::nesting::Spent;
use crate::query::model::settings::Settings;

/// Java's `String.trim()`.
fn java_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c <= ' ')
}

/// `AbstractQueryTest.ContinueLineReader`: a line followed by lines
/// starting with a space is one line, joined by `\n` and trimmed.
fn logical_lines(text: &str) -> Vec<String> {
    let mut lines = text.lines().peekable();
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        let mut line = line.to_owned();
        if !java_trim(&line).is_empty() {
            while let Some(next) = lines.next_if(|next| next.starts_with(' ')) {
                line = java_trim(&format!("{}\n{next}", java_trim(&line))).to_owned();
            }
        }
        out.push(line);
    }
    out
}

/// `AbstractQueryTest.formatSQL`.
fn format_sql(sql: &str) -> String {
    let mut sql = sql.to_owned();
    let mut start = 0;
    while let Some(index) = sql
        .get(start..)
        .and_then(|rest| rest.find("/* "))
        .map(|at| at + start)
    {
        let end = sql[index..]
            .find(" */")
            .map(|at| at + index)
            .expect("a closed comment");
        sql = format!(
            "{}\n  /* xpath ... {}",
            java_trim(&sql[..index]),
            java_trim(&sql[end..])
        );
        sql = java_trim(&sql).to_owned();
        start = index + 7;
    }
    for word in [
        "union select ",
        "from ",
        "where ",
        "inner join ",
        "on ",
        "and ",
        "or ",
        "order by ",
    ] {
        sql = sql.replace(&format!(" {word}"), &format!("\n  {word}"));
    }
    sql
}

/// Converts `xpath` step by step and checks the optimised statement's
/// [`Statement::units`](super::super::render::Statement::units)
/// against its rendered text.
fn check_units(xpath: &str) {
    let settings = Settings::IMAGE;
    let mut arena = Selectors::default();
    let query: Vec<u16> = xpath.encode_utf16().collect();
    let limits = Limits::IMAGE;
    let Ok(statement) = Converter::new(&settings, limits, &mut arena, Spent::default())
        .convert_to_statement(&query)
    else {
        return;
    };
    let Ok(optimised) = super::optimise(statement, &settings, limits, &mut arena) else {
        return;
    };
    if let Ok(text) = optimised.text(&arena) {
        assert_eq!(optimised.units, text.len(), "{xpath}");
    }
}

/// What `AbstractQueryTest` prints for a conversion: the SQL-2, or
/// `invalid: ` and a `ParseException`'s message, or `error: ` and
/// another exception.
fn got(xpath: &str) -> String {
    match convert(xpath, &Settings::IMAGE) {
        Ok(converted) => String::from_utf16(&converted).expect("vectors are text"),
        Err(error) if error.refusal.is_none() && error.java_class == PARSE_EXCEPTION => {
            format!("invalid: {}", error.message.lossy().replace('\n', " "))
        }
        Err(error) => format!("error: {}: {}", error.java_class, error.message.lossy()),
    }
}

/// Oak's `xpath.txt` (oak-core test resources at jackrabbit-oak-1.90.0,
/// Apache-2.0), every `xpath2sql` line run as `AbstractQueryTest.test`
/// runs it: the expected line matches the conversion as printed or
/// after `formatSQL`.
#[test]
fn every_oak_xpath2sql_vector_holds() {
    let fixture = include_str!("../../../../tests/fixtures/query/xpath.txt");
    let lines = logical_lines(fixture);
    let mut lines = lines.iter().map(|line| java_trim(line));
    let mut known = HashSet::new();
    let (mut vectors, mut invalid) = (0, 0);
    let mut failures = Vec::new();
    while let Some(line) = lines.next() {
        let Some(xpath) = line.strip_prefix("xpath2sql") else {
            continue;
        };
        let xpath = java_trim(xpath);
        check_units(xpath);
        let mut got = got(xpath);
        let formatted = format_sql(&got);
        if !known.insert(xpath.to_owned()) {
            "duplicate xpath2sql query".clone_into(&mut got);
        }
        let expected = lines.next().expect("an expected line");
        vectors += 1;
        if expected.starts_with("invalid: ") {
            invalid += 1;
        }
        if expected != got && expected != formatted {
            failures.push(format!(
                "{xpath}\n  expected: {expected}\n  got:      {formatted}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!((vectors, invalid), (203, 17));
}

/// The SQL-2 text of `xpath`.
fn sql(xpath: &str) -> String {
    let converted =
        convert(xpath, &Settings::IMAGE).unwrap_or_else(|error| panic!("{xpath}: {error}"));
    String::from_utf16(&converted).expect("text")
}

#[test]
fn order_by_score_descending_alone_is_dropped() {
    assert_eq!(
        sql("//*[@a = 1] order by @jcr:score descending"),
        "select [jcr:path], [jcr:score], * from [nt:base] as a where [a] = 1 \
         /* xpath: //*[@a = 1] order by @jcr:score descending */"
    );
    assert!(sql("//*[@a = 1] order by @jcr:score").contains(" order by [jcr:score] /*"));
    assert!(
        sql("//*[@a = 1] order by @jcr:score descending, @b")
            .contains(" order by [jcr:score] desc, [b] /*")
    );
    // without a where clause too
    assert_eq!(
        sql("//* order by @jcr:score descending"),
        "select [jcr:path], [jcr:score], * from [nt:base] as a \
         /* xpath: //* order by @jcr:score descending */"
    );
}

#[test]
fn the_node_type_comes_from_the_first_primary_type_equality() {
    assert_eq!(
        sql("//*[@x = 1 and @jcr:primaryType = 'a' and @jcr:primaryType = 'b']"),
        "select [jcr:path], [jcr:score], * from [a] as a where [x] = 1 \
         and [jcr:primaryType] = 'a' and [jcr:primaryType] = 'b' \
         /* xpath: //*[@x = 1 and @jcr:primaryType = 'a' and @jcr:primaryType = 'b'] */"
    );
    // an explicit type other than nt:base is kept
    assert!(sql("//element(*, nt:file)[@jcr:primaryType = 'a']").contains(" from [nt:file] as a "));
    assert!(sql("//element(*, nt:base)[@jcr:primaryType = 'a']").contains(" from [a] as a "));
    // the raw text, whatever the literal
    assert!(sql("//*[@jcr:primaryType = $t]").contains(" from [t] as a "));
    assert!(sql("//*[@jcr:primaryType = 'it''s']").contains(" from [it's] as a "));
    // not under an or, nor for another operator
    assert!(sql("//*[@jcr:primaryType > 'a']").contains(" from [nt:base] as a "));
}

#[test]
fn several_selectors_take_their_own_node_types() {
    let converted = sql("//x[@jcr:primaryType = 'p']/y[@jcr:primaryType = 'q']");
    assert!(
        converted.contains(" from [p] as a inner join [q] as b "),
        "{converted}"
    );
}

#[test]
fn ors_split_into_unions() {
    assert_eq!(
        sql("//*[@x = 1 or @x = 2 or @y = 3]"),
        "select [jcr:path], [jcr:score], * from [nt:base] as a where [x] in(1, 2) \
         union select [jcr:path], [jcr:score], * from [nt:base] as a where [y] = 3 \
         /* xpath: //*[@x = 1 or @x = 2 or @y = 3] */"
    );
    // the first or moves right; the other terms stay in order
    assert_eq!(
        sql("//*[(@a = 1 or @b = 1) and @c = 1 and (@d = 1 or @e = 1)]"),
        "select [jcr:path], [jcr:score], * from [nt:base] as a where [c] = 1 and [a] = 1 \
         and [d] = 1 union select [jcr:path], [jcr:score], * from [nt:base] as a \
         where [c] = 1 and [a] = 1 and [e] = 1 \
         union select [jcr:path], [jcr:score], * from [nt:base] as a \
         where [c] = 1 and [b] = 1 and [d] = 1 \
         union select [jcr:path], [jcr:score], * from [nt:base] as a \
         where [c] = 1 and [b] = 1 and [e] = 1 \
         /* xpath: //*[(@a = 1 or @b = 1) and @c = 1 and (@d = 1 or @e = 1)] */"
    );
}

#[test]
fn a_union_carries_the_order_options_flags_and_comment() {
    assert_eq!(
        sql("explain measure //*[@a = 1 or @b = 2] order by @c option(traversal ok)"),
        "explain measure select [jcr:path], [jcr:score], * from [nt:base] as a \
         where [a] = 1 union select [jcr:path], [jcr:score], * from [nt:base] as a \
         where [b] = 2 order by [c] option(traversal OK) \
         /* xpath: //*[@a = 1 or @b = 2] order by @c option(traversal ok) */"
    );
    // a path union drops its own order by score descending
    assert!(
        sql("/jcr:root/(a | b)//*[@x = 1] order by @jcr:score descending")
            .ends_with(" order by @jcr:score descending */")
    );
    assert!(
        sql("/jcr:root/(a | b)//*[@x = 1] order by @jcr:score")
            .ends_with(" order by @jcr:score */ order by [jcr:score]")
    );
}

#[test]
fn primary_type_ors_split_per_node_type() {
    assert_eq!(
        sql("//*[@jcr:primaryType = 'a' or @jcr:primaryType = 'b']"),
        "select [jcr:path], [jcr:score], * from [a] as a where [jcr:primaryType] = 'a' \
         union select [jcr:path], [jcr:score], * from [b] as a \
         where [jcr:primaryType] = 'b' \
         /* xpath: //*[@jcr:primaryType = 'a' or @jcr:primaryType = 'b'] */"
    );
}

/// `//*[@p0 = 1 or @p1 = 1 or …]` with `n` terms.
fn or_chain(n: usize) -> String {
    let terms: Vec<String> = (0..n).map(|i| format!("@p{i} = 1")).collect();
    format!("//*[{}]", terms.join(" or "))
}

#[test]
fn past_max_union_members_the_statement_stays_whole() {
    // `MAX_UNION` lies past the image's tree bound (`TREE_DEPTH_LIMIT`):
    // these trees are checked under a wider one.
    let wide = Limits {
        condition_depth: 2000,
        union_statements: 2000,
        ..Limits::IMAGE
    };
    let selects = |xpath: &str| {
        let converted = convert_with(xpath, &Settings::IMAGE, wide).expect("converts");
        String::from_utf16(&converted)
            .expect("text")
            .matches("select ")
            .count()
    };
    assert_eq!(selects(&or_chain(1001)), 1001);
    assert_eq!(selects(&or_chain(1002)), 1);
    // 2^10 members pass the bound
    let ors: Vec<String> = (0..10)
        .map(|i| format!("(@a{i} = 1 or @b{i} = 1)"))
        .collect();
    assert_eq!(selects(&format!("//*[{}]", ors.join(" and "))), 1);
    let ors: Vec<String> = (0..9)
        .map(|i| format!("(@a{i} = 1 or @b{i} = 1)"))
        .collect();
    assert_eq!(selects(&format!("//*[{}]", ors.join(" and "))), 512);
    // Under `Limits::IMAGE` (`UNION_STATEMENTS_LIMIT = 1024`),
    // `or_chain(1001)` and `pairs(9)` (512) convert cleanly, while
    // `or_chain(1002)` and `pairs(10)` stay whole past `max_union`.
    let pairs = |count: usize| {
        let ors: Vec<String> = (0..count)
            .map(|i| format!("(@a{i} = 1 or @b{i} = 1)"))
            .collect();
        format!("//*[{}]", ors.join(" and "))
    };
    assert_eq!(
        String::from_utf16(&convert(&or_chain(1001), &Settings::IMAGE).expect("converts"))
            .expect("text")
            .matches("select ")
            .count(),
        1001
    );
    assert_eq!(
        String::from_utf16(&convert(&pairs(9), &Settings::IMAGE).expect("converts"))
            .expect("text")
            .matches("select ")
            .count(),
        512
    );
    // Combining a path union with an OR split past
    // `UNION_STATEMENTS_LIMIT` (2 * 513 = 1026 statements) is refused.
    let half_split: Vec<String> = (0..513).map(|i| format!("@p{i} = 1")).collect();
    let combined = format!("/jcr:root/(a|b)/*[{}]", half_split.join(" or "));
    let refused = convert(&combined, &Settings::IMAGE).expect_err("refused");
    assert_eq!(refused.refusal, Some("R-query-stack-depth"));
}

/// The refusal `convert_with` raises.
fn refusal(xpath: &str, limits: Limits) -> QueryError {
    convert_with(xpath, &Settings::IMAGE, limits).expect_err("refused")
}

#[test]
fn trees_the_split_builds_are_depth_bounded() {
    let limits = Limits {
        condition_depth: 40,
        union_statements: 40,
        ..Limits::IMAGE
    };
    // two chains of 30 within the bound, flattened into one of 60
    let a: Vec<String> = (0..30).map(|i| format!("@a{i} = 1")).collect();
    let b: Vec<String> = (0..30).map(|i| format!("@b{i} = 1")).collect();
    let xpath = format!(
        "//*[({}) and ({}) and (@x = 1 or @y = 1)]",
        a.join(" and "),
        b.join(" and ")
    );
    let error = refusal(&xpath, limits);
    assert_eq!(error.refusal, Some("R-query-stack-depth"), "{error}");
    // without an or the flattened chain is never used
    let xpath = format!("//*[({}) and ({})]", a.join(" and "), b.join(" and "));
    assert!(convert_with(&xpath, &Settings::IMAGE, limits).is_ok());
    // a union of more members than the bound
    let error = refusal(&or_chain(50), limits);
    assert_eq!(error.refusal, Some("R-query-stack-depth"), "{error}");
}

#[test]
fn the_split_text_is_size_bounded() {
    let plain = convert(&or_chain(3), &Settings::IMAGE).expect("converts");
    let limits = Limits {
        converted_units: plain.len() - 1,
        ..Limits::IMAGE
    };
    assert_eq!(refusal(&or_chain(3), limits).refusal, Some("R-query-heap"));
}

#[test]
fn multi_branch_unions_exceeding_limit_fail_promptly() {
    let small = Limits {
        union_statements: 16,
        ..Limits::IMAGE
    };
    assert_eq!(
        refusal(&or_chain(1001), small).refusal,
        Some("R-query-stack-depth")
    );

    let branches: Vec<String> = (0..64).map(|i| format!("b{i}")).collect();
    let ors: Vec<String> = (0..200).map(|i| format!("@p{i} = 1")).collect();
    let multi_branch = format!("/jcr:root/({})/*[{}]", branches.join("|"), ors.join(" or "));
    assert_eq!(
        refusal(&multi_branch, Limits::IMAGE).refusal,
        Some("R-query-stack-depth")
    );
}

#[test]
fn or_branches_anded_with_deep_and_chain_optimize_linearly() {
    let ors: Vec<String> = (0..505).map(|i| format!("@o{i} = 1")).collect();
    let ands: Vec<String> = (0..150).map(|i| format!("@a{i} = 1")).collect();
    let xpath = format!("//*[({}) and ({})]", ors.join(" or "), ands.join(" and "));
    let started = std::time::Instant::now();
    let converted = convert(&xpath, &Settings::IMAGE).expect("converts");
    let elapsed = started.elapsed();
    assert!(
        elapsed.as_secs_f64() < 5.0,
        "505-OR x 150-AND conversion took {elapsed:?}"
    );
    let sql = String::from_utf16(&converted).expect("utf16");
    assert_eq!(sql.matches("select ").count(), 505);
}

#[test]
fn left_deep_or_chain_with_inner_and_simplifications_optimizes_linearly() {
    // Run on a thread sized like `xpath::convert_with` for depth 1,500.
    let (elapsed, leftmost_text) = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let mut arena = Selectors::default();
            let sel = arena.add(Selector {
                name: u16::from(b'a'),
                only_selector: true,
                ..Selector::default()
            });
            let term = |i: usize| -> Expr {
                let p = Expression::property(sel, units(&format!("p{i}")), false);
                let q = Expression::property(sel, units(&format!("q{i}")), false);
                let eq_p = Expression::condition(p, "=", Some(Expression::number(units("1"))));
                let q1 =
                    Expression::condition(q.clone(), "=", Some(Expression::number(units("1"))));
                let q2 = Expression::condition(q, "=", Some(Expression::number(units("2"))));
                Expression::and(eq_p, Expression::or(q1, q2))
            };
            let mut expr = term(0);
            for i in 1..1500 {
                expr = Expression::or(expr, term(i));
            }
            let started = std::time::Instant::now();
            let optimized =
                optimize_expression(&expr, &Settings::IMAGE, &arena).expect("optimizes");
            let elapsed = started.elapsed();

            let mut cursor = &optimized;
            for _ in 0..1499 {
                let Kind::Condition {
                    left: Some(left),
                    operator: "or",
                    right: Some(right),
                    ..
                } = &cursor.kind
                else {
                    panic!("expected left-deep or chain");
                };
                assert!(matches!(
                    right.kind,
                    Kind::Condition {
                        operator: "and",
                        ..
                    }
                ));
                cursor = left;
            }
            let rendered = cursor.text(&arena).expect("renders");
            (elapsed, String::from_utf16(&rendered).expect("utf16"))
        })
        .expect("spawn")
        .join()
        .expect("join");
    assert!(
        elapsed.as_secs_f64() < 1.0,
        "1,500-term left-deep OR optimize_expression took {elapsed:?}"
    );
    assert_eq!(leftmost_text, "[p0] = 1 and [q0] in(1, 2)");
}

#[test]
fn right_deep_or_spine_with_outer_ors_optimizes_linearly() {
    let (elapsed, rendered_tail) = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let mut arena = Selectors::default();
            let sel = arena.add(Selector {
                name: u16::from(b'a'),
                only_selector: true,
                ..Selector::default()
            });
            let gt_a = || {
                Expression::condition(
                    Expression::property(sel, units("a"), false),
                    ">",
                    Some(Expression::number(units("0"))),
                )
            };
            let eq_primary = |val: &str| {
                Expression::condition(
                    Expression::property(sel, units("jcr:primaryType"), false),
                    "=",
                    Some(Expression::string(units(val))),
                )
            };

            // 1,500 right-nested `(@a > 0 or (@jcr:primaryType='a' or ...))`
            let mut spine = eq_primary("a");
            for i in (0..1_500).rev() {
                let term = if i % 2 == 0 { gt_a() } else { eq_primary("a") };
                spine = Expression::or(term, spine);
            }
            // Also include a right-deep primaryType spine ending in `@a > 0`
            // so `common_left_part` must descend through matching `or` nodes.
            let mut primary_spine = gt_a();
            for _ in 0..1_500 {
                primary_spine = Expression::or(eq_primary("a"), primary_spine);
            }

            let mut combined =
                Expression::or(Expression::or(spine, primary_spine), eq_primary("b"));
            for i in 0..500 {
                let outer = Expression::condition(
                    Expression::property(sel, units(&format!("o{i}")), false),
                    "=",
                    Some(Expression::number(units("1"))),
                );
                combined = Expression::or(combined, outer);
            }

            let started = std::time::Instant::now();
            let optimized =
                optimize_expression(&combined, &Settings::IMAGE, &arena).expect("optimizes");
            let elapsed = started.elapsed();

            let Kind::Condition {
                right: Some(right),
                operator: "or",
                ..
            } = &optimized.kind
            else {
                panic!("expected outer OR");
            };
            let rendered = right.text(&arena).expect("renders");
            (elapsed, String::from_utf16(&rendered).expect("utf16"))
        })
        .expect("spawn")
        .join()
        .expect("join");
    assert!(
        elapsed.as_secs_f64() < 1.0,
        "1,500-deep right-nested OR optimize_expression took {elapsed:?}"
    );
    assert_eq!(rendered_tail, "[o499] = 1");
}
