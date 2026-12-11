//! QE §14 #17–#27 end to end: in-memory ordering, `DISTINCT`, limit and
//! offset, `EXPLAIN MEASURE` and `MEASURE` over F2 and F3, and the
//! reference index over F4.

use super::qe::{UUID, explained, p, p_order, plan_of, property, qe, selector};

/// The children of `/content/qe/p`, ordered by `order`.
fn ordered(order: &str) -> Vec<String> {
    let run = qe(&format!(
        "SELECT * FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') ORDER BY {order}"
    ));
    assert_eq!(run.ok(), 30);
    run.paths()
}

/// `n01` (`1`) and `n10` (`[1]`) compare equal and keep their arrival
/// (child-map) order.
fn tie() -> Vec<String> {
    p_order()
        .into_iter()
        .filter(|path| *path == p(1) || *path == p(10))
        .collect()
}

fn paths(indexes: impl IntoIterator<Item = usize>) -> Vec<String> {
    indexes.into_iter().map(p).collect()
}

/// The single `LONG` values 11…29 (no exceptions among them).
fn plain_from_eleven() -> impl DoubleEndedIterator<Item = usize> {
    11..30
}

// QE §14 #17, §7.2: null first; every LONG before the STRING `'5'`
// (higher tag first); `[1, 2]` before `1` (a list running out sorts
// after); `1` and `[1]` tie.
#[test]
fn order_by_a_mixed_property_ascending() {
    let mut expected = paths([7, 0, 9]);
    expected.extend(tie());
    expected.extend(paths([2, 3, 4, 6, 8]));
    expected.extend(paths(plain_from_eleven()));
    expected.push(p(5));
    assert_eq!(ordered("[num]"), expected);
}

// QE §14 #18, §7.2: descending negates the comparison (null last, the
// STRING first); ties keep their arrival order.
#[test]
fn order_by_a_mixed_property_descending() {
    let mut expected = vec![p(5)];
    expected.extend(paths(plain_from_eleven().rev()));
    expected.extend(paths([8, 6, 4, 3, 2]));
    expected.extend(tie());
    expected.extend(paths([9, 0, 7]));
    assert_eq!(ordered("[num] DESC"), expected);
}

// QE §14 #19, §7.2: case-sensitive UTF-16 order, nulls first in arrival
// order.
#[test]
fn order_by_title_is_case_sensitive() {
    let mut expected: Vec<String> = p_order()
        .into_iter()
        .filter(|path| path[path.len() - 2..].parse::<usize>().expect("a number") >= 5)
        .collect();
    // `B` < `a` < `b` < `z` < `é`.
    expected.extend(paths([1, 2, 0, 4, 3]));
    assert_eq!(ordered("[title]"), expected);
}

// QE §14 #20: paths order as strings.
#[test]
fn order_by_path_descending() {
    assert_eq!(ordered("[jcr:path] DESC"), paths((0..30).rev()));
}

// QE §14 #21, §7.2: the second key decides within the first.
#[test]
fn order_by_two_keys() {
    // `x`: 28…12, 8, 6, 4, 2, then `[1]` (above 0, below 2), then 0.
    let mut expected = paths((12..30).step_by(2).rev());
    expected.extend(paths([8, 6, 4, 2, 10, 0]));
    // `y`: the STRING first, 29…11, 3, `1` before `[1, 2]`, null last.
    expected.push(p(5));
    expected.extend(paths((11..30).step_by(2).rev()));
    expected.extend(paths([3, 1, 9, 7]));
    assert_eq!(ordered("[kind], [num] DESC"), expected);
}

// QE §14 #22, §7.4: distinct compares the paths too, so no row collapses.
#[test]
fn distinct_keeps_rows_of_different_paths() {
    let run =
        qe("SELECT DISTINCT [kind] FROM [nt:unstructured] WHERE ISCHILDNODE('/content/qe/p')");
    assert_eq!(run.ok(), 30);
    let arrival = p_order();
    assert_eq!(run.paths(), arrival);
    let kinds: Vec<Vec<String>> = arrival
        .iter()
        .map(|path| {
            let index: usize = path[path.len() - 2..].parse().expect("a number");
            vec![if index.is_multiple_of(2) { "x" } else { "y" }.to_owned()]
        })
        .collect();
    assert_eq!(run.values(), kinds);
}

// QE §14 #23, §2.4: offset then limit, over the arrival order and over
// the sorted rows.
#[test]
fn offset_and_limit_page_the_rows() {
    let run =
        qe("SELECT * FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') OPTION(LIMIT 5, OFFSET 3)");
    assert_eq!(run.ok(), 5);
    assert_eq!(run.paths(), p_order()[3..8]);
    let run = qe(
        "SELECT * FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') \
         ORDER BY [jcr:path] OPTION(LIMIT 5, OFFSET 3)",
    );
    assert_eq!(run.ok(), 5);
    assert_eq!(run.paths(), paths(3..8));
}

// QE §14 #24, §10.1: the cost suffix, and the statement keeps `MEASURE`.
#[test]
fn explain_measure_appends_the_cost() {
    let run = qe("EXPLAIN MEASURE SELECT * FROM [nt:base] WHERE [kind] = 'x'");
    let (plan, statement) = explained(&run);
    assert_eq!(
        plan,
        format!(
            "{} cost: {{ \"nt:base\": 17.0 }}",
            selector("nt:base", "nt:base", &property("qeKind", "'x'", "17.0"))
        )
    );
    assert_eq!(
        statement,
        "MEASURE SELECT * FROM [nt:base] WHERE [kind] = 'x'"
    );
}

// QE §14 #25, §10.3: the rows that passed, then the selector's scans.
// The columns are the measured query's (QL §12.5, observed in the image),
// not the `selector`/`scanCount` Oak sets internally.
#[test]
fn measure_reports_the_counts() {
    let run = qe("MEASURE SELECT * FROM [nt:base] WHERE [kind] = 'x'");
    assert_eq!(run.ok(), 2);
    assert_eq!(run.values(), [["query", "15"], ["nt:base", "15"]]);
    // `Row.getPath()` has no selector to read.
    assert!(run.collected.rows.iter().all(|row| row.path.is_none()));
}

// QE §14 #26, §6.4: the reference plan; the referrers' parents.
#[test]
fn a_reference_lookup_finds_the_referrers() {
    let statement =
        format!("SELECT * FROM [nt:base] WHERE PROPERTY([ref], 'Reference') = '{UUID}'");
    let run = qe(&statement);
    assert_eq!(run.ok(), 2);
    assert_eq!(
        run.path_set(),
        super::set(&["/content/qe/r/r1", "/content/qe/r/r2"])
    );
    assert_eq!(
        plan_of(&statement),
        selector(
            "nt:base",
            "nt:base",
            &format!("reference\n    on: property([ref], 'Reference') = '{UUID}'\n")
        )
    );
}

// QE §14 #27, §6.4: `*` keeps every property name; the weak storage.
#[test]
fn a_weak_reference_lookup_keeps_every_name() {
    let statement =
        format!("SELECT * FROM [nt:base] WHERE PROPERTY(*, 'WeakReference') = '{UUID}'");
    let run = qe(&statement);
    assert_eq!(run.ok(), 1);
    assert_eq!(run.paths(), ["/content/qe/r/r3"]);
    assert_eq!(
        plan_of(&statement),
        selector(
            "nt:base",
            "nt:base",
            &format!("reference\n    on: property([*], 'WeakReference') = '{UUID}'\n")
        )
    );
}
