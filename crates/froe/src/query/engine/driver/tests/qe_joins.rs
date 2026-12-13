//! QE §14 #35–#45 end to end: joins, explicit unions, index options,
//! traversal refusal, the read limit, the counter's estimate, hidden
//! paths and an `XPath` query, over the F1–F4 and F6 fixtures.

use crate::query::model::settings::Settings;
use crate::query::{ErrorPhase, Language};
use crate::writer::content_edit::fixture::Node;

use super::qe::{
    ALL_NODES, child_order, counter, key_rows, p, p_order, plan_of, property, qe, selector,
    traverse,
};
use super::{request, run_with};

/// The x nodes of F2 by `num` ascending: `[1]` (`n10`) between 0 and 2.
fn x_by_num() -> Vec<String> {
    let mut expected = vec![p(0), p(10)];
    expected.extend([2, 4, 6, 8].into_iter().map(p));
    expected.extend((12..30).step_by(2).map(p));
    expected
}

// QE §14 #35, §3.2, §8.2–§8.3: the greedy order puts the one-node side
// first; the other side's `//path/from/join` placeholder leaves its plan
// unrestricted, and each left row restricts it at execution.
#[test]
fn an_inner_join_is_ordered_greedily() {
    let from = "FROM [nt:base] AS a INNER JOIN [nt:base] AS b ON ISCHILDNODE(b, a) \
                WHERE a.[jcr:path] = '/content/qe/t'";
    assert_eq!(
        plan_of(&format!("SELECT * {from}")),
        format!(
            "{} inner join {} on ischildnode([b], [a])",
            selector("nt:base", "a", &traverse("oneNode: /content/qe/t", "1.0")),
            selector("nt:base", "b", &traverse(ALL_NODES, "20100.0"))
        )
    );
    let run = qe(&format!("SELECT a.[jcr:path], b.[jcr:path] {from}"));
    run.ok();
    let expected: Vec<Vec<String>> = child_order(super::qe::qe_store(true), "/content/qe/t")
        .into_iter()
        .map(|name| vec!["/content/qe/t".to_owned(), format!("/content/qe/t/{name}")])
        .collect();
    assert_eq!(run.values(), expected);
}

/// The F2 nodes an equi-join on `num` pairs with node `index` (§8.1):
/// single values equal after conversion, a single value in an array,
/// and equal arrays.
fn partners(index: usize) -> Vec<usize> {
    match index {
        1 => vec![1, 9, 10],
        2 => vec![2, 9],
        7 => Vec::new(),
        9 => vec![1, 2, 9],
        10 => vec![1, 10],
        _ => vec![index],
    }
}

fn index_of(path: &str) -> usize {
    path[path.len() - 2..].parse().expect("a number")
}

/// The partners of `path`, in the right side's (child-map) order.
fn partner_paths(path: &str) -> Vec<String> {
    let wanted = partners(index_of(path));
    p_order()
        .into_iter()
        .filter(|other| wanted.contains(&index_of(other)))
        .collect()
}

const EQUI: &str = "ON a.[num] = b.[num] WHERE ISCHILDNODE(a, '/content/qe/p')";

// QE §14 #36, §8.1: left rows in order, each with its partners in the
// right side's order, or once with a null right side.
#[test]
fn a_left_outer_join_keeps_unmatched_rows() {
    let from = format!("FROM [nt:unstructured] AS a LEFT OUTER JOIN [nt:unstructured] AS b {EQUI}");
    let run = qe(&format!("SELECT a.[jcr:path], b.[jcr:path] {from}"));
    run.ok();
    let mut expected = Vec::new();
    for left in p_order() {
        let right = partner_paths(&left);
        if right.is_empty() {
            expected.push(vec![left.clone(), "null".to_owned()]);
        }
        expected.extend(right.into_iter().map(|right| vec![left.clone(), right]));
    }
    assert_eq!(run.values(), expected);
    assert_eq!(
        plan_of(&format!("SELECT * {from}")),
        format!(
            "{} left outer join {} on [a].[num] = [b].[num]",
            selector(
                "nt:unstructured",
                "a",
                &traverse("onlyDirectChildren: /content/qe/p", "65.0")
            ),
            selector("nt:unstructured", "b", &traverse(ALL_NODES, "20100.0"))
        )
    );
}

// QE §14 #37, §8.1: a right outer join is planned as a left outer join
// with the sides swapped; the `WHERE` on the now-right side drops the
// unmatched rows.
#[test]
fn a_right_outer_join_is_rewritten() {
    let from =
        format!("FROM [nt:unstructured] AS a RIGHT OUTER JOIN [nt:unstructured] AS b {EQUI}");
    let run = qe(&format!("SELECT a.[jcr:path], b.[jcr:path] {from}"));
    run.ok();
    let mut expected = Vec::new();
    for right in p_order() {
        expected.extend(
            partner_paths(&right)
                .into_iter()
                .map(|left| vec![left, right.clone()]),
        );
    }
    assert_eq!(run.values(), expected);
    assert_eq!(
        plan_of(&format!("SELECT * {from}")),
        format!(
            "{} left outer join {} on [a].[num] = [b].[num]",
            selector("nt:unstructured", "b", &traverse(ALL_NODES, "20100.0")),
            selector(
                "nt:unstructured",
                "a",
                &traverse("onlyDirectChildren: /content/qe/p", "65.0")
            )
        )
    );
}

const KIND_X: &str = "SELECT * FROM [nt:base] WHERE [kind] = 'x'";

// QE §14 #38, §7.5–§7.6, §10.2: left rows then right rows; `UNION`
// drops a repeated row, `UNION ALL` keeps it.
#[test]
fn an_explicit_union_gives_left_then_right() {
    let three = "SELECT * FROM [nt:base] WHERE [num] = 3";
    let mut expected = key_rows("x");
    expected.push(p(3));
    for union in ["UNION", "UNION ALL"] {
        let run = qe(&format!("{KIND_X} {union} {three}"));
        run.ok();
        assert_eq!(run.paths(), expected, "{union}");
    }
    let four = "SELECT * FROM [nt:base] WHERE [num] = 4";
    let run = qe(&format!("{KIND_X} UNION {four}"));
    run.ok();
    assert_eq!(run.paths(), key_rows("x"));
    let run = qe(&format!("{KIND_X} UNION ALL {four}"));
    run.ok();
    let mut expected = key_rows("x");
    expected.push(p(4));
    assert_eq!(run.paths(), expected);
    let left = selector("nt:base", "nt:base", &property("qeKind", "'x'", "17.0"));
    let right = selector("nt:base", "nt:base", &traverse(ALL_NODES, "20100.0"));
    assert_eq!(
        plan_of(&format!("{KIND_X} UNION {three}")),
        format!("{left} union {right}")
    );
    assert_eq!(
        plan_of(&format!("{KIND_X} UNION ALL {three}")),
        format!("{left} union all {right}")
    );
}

// QE §14 #39, §7.6: each side sorted, then merged.
#[test]
fn an_ordered_union_merges_the_sides() {
    let run = qe(&format!(
        "{KIND_X} UNION SELECT * FROM [nt:base] WHERE [num] = 3 ORDER BY [num]"
    ));
    run.ok();
    let mut expected = x_by_num();
    expected.insert(3, p(3));
    assert_eq!(run.paths(), expected);
}

// QE §14 #40, §6.2.1: `INDEX NAME` of the definition keeps it; a tag no
// definition carries rules every definition out, so the query traverses.
#[test]
fn index_name_and_tag_options_select_definitions() {
    let named = format!("{KIND_X} OPTION(INDEX NAME qeKind)");
    let run = qe(&named);
    run.ok();
    assert_eq!(run.paths(), key_rows("x"));
    assert_eq!(
        plan_of(&named),
        selector("nt:base", "nt:base", &property("qeKind", "'x'", "17.0"))
    );
    let tagged = format!("{KIND_X} OPTION(INDEX TAG nope)");
    let run = qe(&tagged);
    run.ok();
    let expected: Vec<String> = p_order()
        .into_iter()
        .filter(|path| index_of(path).is_multiple_of(2))
        .collect();
    assert_eq!(run.paths(), expected);
    assert_eq!(
        plan_of(&tagged),
        selector("nt:base", "nt:base", &traverse(ALL_NODES, "20100.0"))
    );
}

// QE §14 #41, §5.5: the refusal's text.
#[test]
fn traversal_fail_refuses_a_traversal() {
    let run = qe("SELECT * FROM [nt:base] OPTION(TRAVERSAL FAIL)");
    let error = run.error();
    assert_eq!(error.phase, ErrorPhase::BeforeRows);
    assert_eq!(
        error.to_string(),
        "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: \
         Traversal query (query without index): SELECT * FROM [nt:base] \
         OPTION(TRAVERSAL FAIL); called by (<function not configured>); consider creating an index"
    );
    assert_eq!(run.collected.rows, Vec::new());
}

// QE §14 #42, §6.1: over 101000 nodes the 101000th read fails; the
// cursor returned 100998 rows and the JCR caller's look-ahead printed all
// but the last, the repository's pre-order prefix.
#[test]
fn the_read_limit_stops_a_large_traversal() {
    let mut bulk = Node::typed("nt:unstructured");
    for parent in 0..102 {
        let node = (0..1000).fold(Node::default(), |node, child| {
            node.child(&format!("c{child:03}"), Node::default())
        });
        bulk = bulk.child(&format!("b{parent:03}"), node);
    }
    let content = Node::typed("nt:unstructured").child("qe", Node::default().child("bulk", bulk));
    let run = run_with(
        vec![("content", content)],
        &request("SELECT * FROM [nt:base]"),
        &Settings::IMAGE,
    );
    let error = run.error();
    assert_eq!(error.phase, ErrorPhase::WhileIterating);
    assert_eq!(
        error.message,
        "The query read or traversed more than 100000 nodes. To avoid affecting other tasks, \
         processing was stopped."
    );
    assert_eq!(run.collected.rows.len(), 100_997);
    assert_eq!(run.paths()[0], "/");
}

// QE §14 #43, §5.6: before the counter sampled `/content/qe/big` the
// estimate is the fallback 2000; after, its `:cnt` plus the resolution.
#[test]
fn estimated_entries_follow_the_counter() {
    let explain = |counts: &[(&str, i64)]| {
        let big = (0..1200).fold(Node::typed("nt:unstructured"), |node, child| {
            node.child(&format!("n{child:04}"), Node::typed("nt:unstructured"))
        });
        let content = Node::typed("nt:unstructured")
            .child("qe", Node::typed("nt:unstructured").child("big", big));
        let index = Node::typed("nt:unstructured").child("counter", counter(counts));
        let run = run_with(
            vec![("content", content), ("oak:index", index)],
            &request("EXPLAIN SELECT * FROM [nt:base] WHERE ISDESCENDANTNODE('/content/qe/big')"),
            &Settings::IMAGE,
        );
        assert_eq!(run.ok(), 1);
        run.values()[0][0].clone()
    };
    let plan = |entries: &str| {
        selector(
            "nt:base",
            "nt:base",
            &traverse("allDescendents: /content/qe/big", entries),
        )
    };
    assert_eq!(explain(&[("/", 20_000)]), plan("2000.0"));
    assert_eq!(
        explain(&[("/", 20_000), ("/content/qe/big", 1200)]),
        plan("1300.0")
    );
}

// QE §14 #44, §6.1: below an index definition only its hidden `:index`
// lies, which the traversal skips.
#[test]
fn hidden_nodes_are_never_returned() {
    let run = qe("SELECT * FROM [nt:base] WHERE ISDESCENDANTNODE('/oak:index/qeKind')");
    assert_eq!(run.ok(), 0);
}

// QE §14 #45: XPath reaches the same engine: the property index, then the
// sort.
#[test]
fn an_xpath_query_runs_through_the_engine() {
    let mut given = request("/jcr:root/content/qe/p/*[@kind = 'x'] order by @num");
    given.language = Language::XPath;
    let run = run_with(super::qe::qe_store(true), &given, &Settings::IMAGE);
    run.ok();
    assert_eq!(run.paths(), x_by_num());
}
