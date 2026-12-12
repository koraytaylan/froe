//! The `languages` query phase: QL §14 cases 1–38, the three languages,
//! their conversions and their texts, each compared through the shared
//! comparison ([`super::compare_cases`]).
//!
//! **One named case per specification case.** A case the specification
//! lists with several statements (#14, #15, #24, #26, #28, #30) has one
//! named case per statement, `#24 (3)` and so on. Where a statement selects
//! `*`, whose columns carry no path, a companion case `… [jcr:path]` runs
//! the same statement selecting `[jcr:path]` (and the values the case is
//! about), so the rows Oak found are compared path by path (module docs of
//! [`super`]). The `EXPLAIN` companions (`… explain`) compare the plan the
//! case names (#1's index choice, #3's plan).
//!
//! **Typed values.** Besides the text comparison, every case runs again
//! through `froe query --format json`, and each value's JCR type is held to
//! the `PropertyType` Oak's `Row.getValues()` returned for it.
//!
//! **Stores.** Cases 1–37 run on S1 ([`ql_s1`]) plus #37's validator node,
//! written before a restart because `QueryValidator.init` loads the patterns
//! once when the repository starts (QL §13.3). Case 38 needs a store over
//! 100 000 nodes, which would end every whole-repository statement above at
//! the read limit, so it runs on a later copy of the same volume with
//! [`build_wide`]'s children added.
//!
//! **Quiet lanes.** [`wait_for_the_async_lane`] guarantees the fixtures
//! are indexed, not its own last nudge of the probe resource, which a
//! later cycle may index while Oak answers; the `/oak:index/lucene`
//! update then adds a document, so the store copied afterwards has one
//! more `maxDoc` than the searcher Oak scored with (observed: #20's score
//! with `maxDocs` 8279 in Oak, 8280 in the copy). The phase pauses every
//! lane once the wait returns, so the store Oak answers from is the store
//! froe reads.
//!
//! **Cases the image plans differently from the specification's text.**
//! The image's node-type index covers `[nt:unstructured]`, so #23's
//! statement answers rows instead of failing, #3's plan prints no `in(…)`
//! and #4–5 run the original OR on that index. Each keeps its specification
//! statement and gains an `[nt:base]` companion that no index serves: the
//! traversal text, the traversal plan (which prints no `in(…)` either), and
//! the OR with no index on either side, which Oak runs as one traversal.
//!
//! **#23's caller.** QL §14 #23 compares the traversal text up to
//! `; called by`, and SCOPE decides that froe names `froe query` there
//! (QL §16). The case compares the whole text with the caller between
//! `; called by ` and `; consider creating an index` replaced by froe's; a
//! text without that shape is compared unchanged. In the image Oak's
//! caller read `(<function not configured>)`.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::super::fixtures::{
    build_wide, exists, install_fixture_probes, ql_s1, wait_for_the_async_lane,
};
use super::*;

/// The phase's Sling port, distinct from the other query tests' ports.
const PORT: u16 = 8168;

/// The phase's container, reused by name for each boot.
const CONTAINER: &str = "froe-query-languages";

/// The caller `froe query` names in the traversal text (QL §13.2).
const FROE_CALLER: &str = "froe query";

/// QL §14 #37's validator pattern node.
const VALIDATOR: &str = "/oak:index/queryValidator/v";

/// QL §14 #38's wide parent, and how many children it gets.
const WIDE_PARENT: &str = "/content/languages-wide";
const WIDE_CHILDREN: usize = 100_001;

/// Every how many wide children one gets `x = 1`, so rows match before
/// the read limit wherever in the traversal the parent falls.
const WIDE_MATCH_EVERY: usize = 997;

/// An SQL-2 case.
fn sql2(name: &'static str, statement: &'static str) -> QueryCase<'static> {
    QueryCase::new(name, ProbeQuery::sql2(statement))
}

/// An SQL-2 `EXPLAIN` case: the probe reads `plan` and `statement`.
fn explain(name: &'static str, statement: &'static str) -> QueryCase<'static> {
    QueryCase::new(name, ProbeQuery::sql2(statement).explain())
}

/// An `XPath` case.
fn xpath(name: &'static str, statement: &'static str) -> QueryCase<'static> {
    QueryCase::new(
        name,
        ProbeQuery::sql2(statement).in_language(Language::XPath),
    )
}

/// QL §14 cases 1–37, in the specification's order.
fn cases() -> Vec<QueryCase<'static>> {
    [
        plans_and_ordering(),
        literals(),
        functions_and_joins(),
        full_text_and_errors(),
        other_languages(),
    ]
    .concat()
}

/// QL §14 cases 1–7: plans, unions and ordering.
fn plans_and_ordering() -> Vec<QueryCase<'static>> {
    vec![
        // 1: the wildcard columns, the paths, and the plan.
        sql2(
            "QL §14 #1",
            "SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, '/content/t')",
        ),
        sql2(
            "QL §14 #1 [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, '/content/t')",
        ),
        explain(
            "QL §14 #1 explain",
            "EXPLAIN SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, '/content/t')",
        ),
        // 2: the multi-valued `d` matches.
        sql2(
            "QL §14 #2",
            "SELECT [jcr:path], [p] FROM [nt:unstructured] WHERE [p] = 'a'",
        ),
        // 3: the HashSet-ordered `in(…)`.
        sql2(
            "QL §14 #3",
            "SELECT * FROM [nt:unstructured] WHERE [p] IN('c', 'a', 'b', 'a') \
             AND ISDESCENDANTNODE('/content')",
        ),
        sql2(
            "QL §14 #3 [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] WHERE [p] IN('c', 'a', 'b', 'a') \
             AND ISDESCENDANTNODE('/content')",
        ),
        explain(
            "QL §14 #3 explain",
            "EXPLAIN SELECT * FROM [nt:unstructured] WHERE [p] IN('c', 'a', 'b', 'a') \
             AND ISDESCENDANTNODE('/content')",
        ),
        explain(
            "QL §14 #3 explain [nt:base]",
            "EXPLAIN SELECT * FROM [nt:base] WHERE [p] IN('c', 'a', 'b', 'a') \
             AND ISDESCENDANTNODE('/content')",
        ),
        // 4–5: OR, and the union Oak may plan for it (§10.4).
        explain(
            "QL §14 #4",
            "EXPLAIN SELECT * FROM [nt:unstructured] AS s WHERE s.[p] = 'a' OR s.[n] = 2",
        ),
        explain(
            "QL §14 #4 [nt:base]",
            "EXPLAIN SELECT * FROM [nt:base] AS s WHERE s.[p] = 'a' OR s.[n] = 2",
        ),
        sql2(
            "QL §14 #5",
            "SELECT * FROM [nt:unstructured] WHERE [p] = 'a' OR [n] = 2",
        ),
        sql2(
            "QL §14 #5 [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] WHERE [p] = 'a' OR [n] = 2",
        ),
        sql2(
            "QL §14 #5 [nt:base]",
            "SELECT [jcr:path] FROM [nt:base] WHERE [p] = 'a' OR [n] = 2",
        ),
        // 6–7: nulls last descending, first ascending.
        sql2(
            "QL §14 #6",
            "SELECT * FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t') ORDER BY [n] DESC",
        ),
        sql2(
            "QL §14 #6 [jcr:path]",
            "SELECT [jcr:path], [n], [p] FROM [nt:unstructured] \
             WHERE ISCHILDNODE('/content/t') ORDER BY [n] DESC",
        ),
        sql2(
            "QL §14 #7",
            "SELECT * FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t') ORDER BY [n]",
        ),
        sql2(
            "QL §14 #7 [jcr:path]",
            "SELECT [jcr:path], [n], [p] FROM [nt:unstructured] \
             WHERE ISCHILDNODE('/content/t') ORDER BY [n]",
        ),
    ]
}

/// QL §14 cases 8–11: literals against stored types.
fn literals() -> Vec<QueryCase<'static>> {
    vec![
        // 8–10: literals against stored types.
        sql2(
            "QL §14 #8",
            "SELECT * FROM [nt:unstructured] WHERE [n] > 1.5",
        ),
        sql2(
            "QL §14 #8 [jcr:path]",
            "SELECT [jcr:path], [n] FROM [nt:unstructured] WHERE [n] > 1.5",
        ),
        sql2(
            "QL §14 #9",
            "SELECT * FROM [nt:unstructured] WHERE [n] > +1.5",
        ),
        sql2(
            "QL §14 #9 [jcr:path]",
            "SELECT [jcr:path], [n] FROM [nt:unstructured] WHERE [n] > +1.5",
        ),
        sql2(
            "QL §14 #10",
            "SELECT * FROM [nt:unstructured] \
             WHERE [d] > CAST('2019-01-01T00:00:00.000Z' AS DATE)",
        ),
        sql2(
            "QL §14 #10 [jcr:path]",
            "SELECT [jcr:path], [d] FROM [nt:unstructured] \
             WHERE [d] > CAST('2019-01-01T00:00:00.000Z' AS DATE)",
        ),
        // 11: a failed CAST.
        sql2(
            "QL §14 #11",
            "SELECT * FROM [nt:unstructured] WHERE [n] = CAST('x' AS LONG)",
        ),
    ]
}

/// QL §14 cases 12–19: functions, relative properties and joins.
fn functions_and_joins() -> Vec<QueryCase<'static>> {
    vec![
        // 12–14: functions.
        sql2(
            "QL §14 #12",
            "SELECT * FROM [nt:unstructured] WHERE LOWER([title]) LIKE 'hello%'",
        ),
        sql2(
            "QL §14 #12 [jcr:path]",
            "SELECT [jcr:path], [title] FROM [nt:unstructured] WHERE LOWER([title]) LIKE 'hello%'",
        ),
        sql2(
            "QL §14 #13",
            "SELECT * FROM [nt:unstructured] WHERE NAME() = 'a' AND ISDESCENDANTNODE('/content')",
        ),
        sql2(
            "QL §14 #13 [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] \
             WHERE NAME() = 'a' AND ISDESCENDANTNODE('/content')",
        ),
        sql2(
            "QL §14 #14 (1)",
            "SELECT * FROM [nt:unstructured] WHERE LOCALNAME() LIKE 'jcr%'",
        ),
        sql2(
            "QL §14 #14 (1) [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] WHERE LOCALNAME() LIKE 'jcr%'",
        ),
        sql2(
            "QL §14 #14 (2)",
            "SELECT * FROM [nt:unstructured] WHERE NAME() = 'jcr:content'",
        ),
        sql2(
            "QL §14 #14 (2) [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] WHERE NAME() = 'jcr:content'",
        ),
        // 15: LENGTH, and its multi-valued error at iteration on `d`.
        sql2(
            "QL §14 #15 (1)",
            "SELECT * FROM [nt:unstructured] WHERE LENGTH([p]) = 1",
        ),
        sql2(
            "QL §14 #15 (1) [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] WHERE LENGTH([p]) = 1",
        ),
        sql2(
            "QL §14 #15 (2)",
            "SELECT [jcr:path] FROM [nt:unstructured] \
             WHERE LENGTH([p]) = 1 AND ISCHILDNODE('/content/t')",
        ),
        // 16–17: a relative property, and its inexistence.
        sql2(
            "QL §14 #16",
            "SELECT * FROM [nt:unstructured] WHERE [jcr:content/title] = 'inner'",
        ),
        sql2(
            "QL §14 #16 [jcr:path]",
            "SELECT [jcr:path], [jcr:content/title] FROM [nt:unstructured] \
             WHERE [jcr:content/title] = 'inner'",
        ),
        sql2(
            "QL §14 #17",
            "SELECT * FROM [nt:unstructured] \
             WHERE [jcr:content/title] IS NULL AND ISCHILDNODE('/content/t')",
        ),
        sql2(
            "QL §14 #17 [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] \
             WHERE [jcr:content/title] IS NULL AND ISCHILDNODE('/content/t')",
        ),
        // 18–19: joins.
        sql2(
            "QL §14 #18",
            "SELECT a.* FROM [nt:unstructured] AS a \
             INNER JOIN [nt:unstructured] AS b ON ISCHILDNODE(b, a) \
             WHERE ISDESCENDANTNODE(a, '/content')",
        ),
        sql2(
            "QL §14 #18 [jcr:path]",
            "SELECT a.[jcr:path], b.[jcr:path] FROM [nt:unstructured] AS a \
             INNER JOIN [nt:unstructured] AS b ON ISCHILDNODE(b, a) \
             WHERE ISDESCENDANTNODE(a, '/content')",
        ),
        sql2(
            "QL §14 #19",
            "SELECT a.*, b.[p] FROM [nt:unstructured] AS a \
             LEFT OUTER JOIN [nt:unstructured] AS b ON ISCHILDNODE(b, a) \
             WHERE ISDESCENDANTNODE(a, '/content')",
        ),
        sql2(
            "QL §14 #19 [jcr:path]",
            "SELECT a.[jcr:path], b.[jcr:path], b.[p] FROM [nt:unstructured] AS a \
             LEFT OUTER JOIN [nt:unstructured] AS b ON ISCHILDNODE(b, a) \
             WHERE ISDESCENDANTNODE(a, '/content')",
        ),
    ]
}

/// QL §14 cases 20–27: full text, options, error texts and MEASURE.
fn full_text_and_errors() -> Vec<QueryCase<'static>> {
    vec![
        // 20–21: full text, with whatever full-text index the image has.
        sql2(
            "QL §14 #20",
            "SELECT * FROM [nt:unstructured] AS s WHERE CONTAINS(s.*, 'hello')",
        ),
        sql2(
            "QL §14 #20 [jcr:path]",
            "SELECT [jcr:path], [jcr:score] FROM [nt:unstructured] AS s \
             WHERE CONTAINS(s.*, 'hello')",
        ),
        sql2(
            "QL §14 #21",
            "SELECT [rep:excerpt] FROM [nt:unstructured] WHERE CONTAINS(*, 'hello')",
        ),
        // 22: the statement's own limit and offset.
        sql2(
            "QL §14 #22",
            "SELECT * FROM [nt:unstructured] WHERE ISDESCENDANTNODE('/content') \
             OPTION(LIMIT 2, OFFSET 1)",
        ),
        sql2(
            "QL §14 #22 [jcr:path]",
            "SELECT [jcr:path] FROM [nt:unstructured] WHERE ISDESCENDANTNODE('/content') \
             OPTION(LIMIT 2, OFFSET 1)",
        ),
        // 23: traversal refused (module docs: the caller).
        sql2(
            "QL §14 #23",
            "SELECT * FROM [nt:unstructured] OPTION(TRAVERSAL FAIL)",
        ),
        sql2(
            "QL §14 #23 [nt:base]",
            "SELECT * FROM [nt:base] WHERE [x] = 1 OPTION(TRAVERSAL FAIL)",
        ),
        // 24: error texts.
        sql2(
            "QL §14 #24 (1)",
            "SELECT * FROM [nt:base] WHERE name =>'Hello'",
        ),
        sql2("QL §14 #24 (2)", "select * fro"),
        sql2("QL §14 #24 (3)", "SELECT * FROM [nt:nope]"),
        sql2("QL §14 #24 (4)", "SELECT * FROM [nt:base] WHERE [x] = +'a'"),
        sql2(
            "QL §14 #24 (5)",
            "SELECT * FROM [nt:base] OPTION(INDEX TAG [a-b])",
        ),
        sql2(
            "QL §14 #24 (6)",
            "SELECT * FROM [nt:base] OPTION(TRAVERSAL MAYBE)",
        ),
        sql2(
            "QL §14 #24 (7)",
            "SELECT * FROM [nt:base] WHERE CONTAINS(., 'x')",
        ),
        sql2("QL §14 #24 (8)", "SELECT * FROM [nt:base] WHERE [x] = 'abc"),
        sql2("QL §14 #24 (9)", "SELECT * FROM [abc"),
        // 25: the selector map a union shares.
        sql2(
            "QL §14 #25",
            "SELECT * FROM [nt:base] AS a UNION SELECT * FROM [nt:base] AS b",
        ),
        // 26: full-text syntax errors at execution.
        sql2(
            "QL §14 #26 (1)",
            "SELECT [jcr:path] FROM [nt:unstructured] WHERE CONTAINS(*, 'a OR')",
        ),
        sql2(
            "QL §14 #26 (2)",
            "SELECT [jcr:path] FROM [nt:unstructured] WHERE CONTAINS(*, '\"abc')",
        ),
        // 27: MEASURE.
        sql2(
            "QL §14 #27",
            "MEASURE SELECT * FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t')",
        ),
    ]
}

/// QL §14 cases 28–37: `XPath`, JCR 1.0 SQL and the validator.
fn other_languages() -> Vec<QueryCase<'static>> {
    vec![
        // 28–34: XPath.
        xpath("QL §14 #28 (1)", "/jcr:root/content/t/*[@p = 'a']"),
        xpath(
            "QL §14 #28 (2)",
            "/jcr:root/content/t//element(*, nt:unstructured)[jcr:like(@p, 'a%')] \
             order by @n descending",
        ),
        xpath(
            "QL §14 #29",
            "/jcr:root/content/(t | t2)/*[@p = 'a' or @n = 2]",
        ),
        xpath("QL §14 #30 (1)", "//*[fn:name() = 'a']"),
        xpath("QL §14 #30 (2)", "//*[fn:name() = 'a b']"),
        xpath("QL §14 #30 (3)", "//*[fn:name() = @p]"),
        xpath("QL §14 #31", "/jcr:root/content/t/*/(@p | @n)"),
        xpath(
            "QL §14 #32",
            "/jcr:root/content/t//*[jcr:contains(., 'hello')]/rep:excerpt(.)",
        ),
        xpath("QL §14 #33", "//*[@jcr:primaryType = 'nope']"),
        xpath("QL §14 #34", "//*[@p = $v]"),
        // 35: JCR 1.0 SQL's added columns.
        QueryCase::new(
            "QL §14 #35",
            ProbeQuery::sql2("SELECT * FROM nt:unstructured WHERE jcr:path LIKE '/content/t/%'")
                .in_language(Language::Sql),
        ),
        // 36: the converted SQL-2 in `statement`.
        QueryCase::new(
            "QL §14 #36",
            ProbeQuery::sql2("explain /jcr:root/content/t/*")
                .in_language(Language::XPath)
                .explain(),
        ),
        // 37: the validator.
        sql2(
            "QL §14 #37",
            "SELECT * FROM [nt:base] WHERE [forbidden] = 1",
        ),
    ]
}

/// QL §14 case 38, on the wide store.
fn wide_cases() -> Vec<QueryCase<'static>> {
    vec![
        sql2(
            "QL §14 #38",
            "SELECT * FROM [nt:base] WHERE [x] = 1 OPTION(TRAVERSAL OK)",
        ),
        sql2(
            "QL §14 #38 [jcr:path]",
            "SELECT [jcr:path] FROM [nt:base] WHERE [x] = 1 OPTION(TRAVERSAL OK)",
        ),
    ]
}

/// Writes #37's validator: a pattern node needs `comment` and `failQuery`
/// as well, or `QueryValidator.init` throws and the repository never
/// starts (`driver/validator.rs`).
fn write_validator(port: u16) {
    if exists(port, VALIDATOR) {
        return;
    }
    let parent = "/oak:index/queryValidator";
    let mut lines = Vec::new();
    if !exists(port, parent) {
        lines.push(probe_line("add-node", &[parent, "nt:unstructured"]));
    }
    lines.push(probe_line("add-node", &[VALIDATOR, "nt:unstructured"]));
    lines.push(probe_line(
        "set",
        &[VALIDATOR, "pattern", "1", "0", ".*forbidden.*"],
    ));
    lines.push(probe_line(
        "set",
        &[VALIDATOR, "comment", "1", "0", "QL §14 #37"],
    ));
    lines.push(probe_line(
        "set",
        &[VALIDATOR, "failQuery", "6", "0", "true"],
    ));
    if let Some(refusal) = oak_run(port, &lines.join("\n")).refusal {
        panic!("Oak refused the validator: {refusal}");
    }
}

/// Writes #38's wide parent and its children, `x = 1` on the parent and
/// on every [`WIDE_MATCH_EVERY`]th child.
fn write_wide(port: u16) {
    build_wide(port, WIDE_PARENT, "w", WIDE_CHILDREN);
    let marker = format!("{WIDE_PARENT}/w{:04}", WIDE_CHILDREN - 1);
    if oak_read(port, &[(marker.clone(), "x".to_owned())])
        .pop()
        .flatten()
        .is_some()
    {
        return;
    }
    let mut paths = vec![WIDE_PARENT.to_owned()];
    paths.extend(
        (0..WIDE_CHILDREN)
            .step_by(WIDE_MATCH_EVERY)
            .map(|index| format!("{WIDE_PARENT}/w{index:04}")),
    );
    paths.push(marker);
    let lines: Vec<String> = paths
        .iter()
        .map(|path| probe_line("set", &[path, "x", "3", "0", "1"]))
        .collect();
    if let Some(refusal) = oak_run(port, &lines.join("\n")).refusal {
        panic!("Oak refused the wide store's markers: {refusal}");
    }
}

/// Waits for the async lane to index the fixtures, then pauses every lane
/// until Sling stops (module docs, *Quiet lanes*).
fn settle_and_pause_lanes(port: u16) {
    wait_for_the_async_lane(port);
    let paused = lucene_reindex_lanes::pause_lanes(port);
    eprintln!("  lanes paused at {paused:?}");
}

/// Starts Sling on the phase's volume and waits for it.
fn boot(volume: &PodmanVolume, feature: &Path) -> PodmanContainer {
    let sling = PodmanContainer::run_detached_with_feature(CONTAINER, PORT, &volume.name, feature);
    wait_for_sling(PORT, CONTAINER);
    sling
}

/// #23's answer with Oak's caller replaced by froe's (module docs).
fn with_froe_caller(case: &QueryCase<'_>, mut answer: OakAnswer) -> OakAnswer {
    if !case.name.starts_with("QL §14 #23") {
        return answer;
    }
    let Some(message) = answer
        .failure
        .as_mut()
        .and_then(|failure| failure.thrown.message.as_mut())
    else {
        return answer;
    };
    let shaped = message.split_once("; called by ").and_then(|(head, rest)| {
        rest.rsplit_once("; consider creating an index")
            .map(|(caller, tail)| (head.to_owned(), caller.to_owned(), tail.to_owned()))
    });
    if let Some((head, caller, tail)) = shaped {
        eprintln!("  {}: Oak's caller is {caller:?}", case.name);
        *message = format!("{head}; called by {FROE_CALLER}; consider creating an index{tail}");
    }
    answer
}

/// The JCR type of every value of one `froe query --format json` row line,
/// `None` for a null; `None` overall when the line is not a row.
fn json_row_types(line: &str) -> Option<Vec<Option<String>>> {
    let body = line.strip_prefix("{\"values\":[")?.strip_suffix("]}")?;
    let mut types = Vec::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, character) in body.char_indices() {
        if in_string {
            match (escaped, character) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match character {
            '"' => in_string = true,
            '{' | '[' => {
                if depth == 0 {
                    let rest = body[index..].strip_prefix("{\"type\":\"")?;
                    types.push(Some(rest[..rest.find('"')?].to_owned()));
                }
                depth += 1;
            }
            '}' | ']' => depth = depth.checked_sub(1)?,
            'n' if depth == 0 => {
                if !body[index..].starts_with("null") {
                    return None;
                }
                types.push(None);
            }
            _ => {}
        }
    }
    Some(types)
}

/// The first value whose JCR type froe's JSON output gives differently
/// from Oak's `Row.getValues()`, if any.
fn type_difference(case: &QueryCase<'_>, oak: &OakAnswer, store: &Path) -> Option<String> {
    let mut query = case.query.clone();
    query.mode = Mode::Rows;
    let mut arguments = froe_query_arguments(store, None, &query);
    assert_eq!(arguments[2], "text", "{arguments:?}");
    "json".clone_into(&mut arguments[2]);
    let output = Command::new(froe_bin())
        .args(&arguments)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("failed to spawn froe {arguments:?}: {error}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let froe_rows: Vec<Vec<Option<String>>> = stdout.lines().filter_map(json_row_types).collect();
    for (row, (oak_row, froe_row)) in oak.rows.iter().zip(&froe_rows).enumerate() {
        let oak_types: Vec<Option<&str>> = oak_row
            .iter()
            .map(|cell| cell.as_ref().map(|cell| cell.property_type.as_str()))
            .collect();
        let froe_types: Vec<Option<&str>> = froe_row.iter().map(Option::as_deref).collect();
        if oak_types != froe_types {
            return Some(format!(
                "{}: row {}'s value types differ: Oak {oak_types:?}, froe {froe_types:?}\n\
                 statement {:?}",
                case.name,
                row + 1,
                case.query.statement
            ));
        }
    }
    None
}

/// Compares `cases` on `store`, text and types; the report of every
/// difference, or `None`.
fn compare(
    phase: &str,
    store: &Path,
    cases: &[QueryCase<'_>],
    answers: &[OakAnswer],
) -> Option<String> {
    let typed: Vec<String> = cases
        .iter()
        .zip(answers)
        .filter_map(|(case, oak)| type_difference(case, oak, store))
        .collect();
    let text = catch_unwind(AssertUnwindSafe(|| {
        compare_cases(phase, store, None, cases, answers);
    }))
    .err()
    .map(|panic| {
        panic
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_else(|| "the comparison panicked".to_owned())
    });
    let mut report = Vec::new();
    report.extend(text);
    if !typed.is_empty() {
        report.push(format!(
            "{phase}: {} cases' value types differ from Oak\n\n{}",
            typed.len(),
            typed.join("\n\n")
        ));
    }
    (!report.is_empty()).then(|| report.join("\n\n"))
}

/// QL §14 cases 1–38 against the pinned image.
#[test]
#[ignore = "requires podman and the pinned apache/sling image"]
fn languages() {
    let volume = PodmanVolume::new(&format!("{CONTAINER}-volume"));
    bootstrap_volume(&format!("{CONTAINER}-bootstrap"), PORT, &volume.name);
    let feature = work_root().join(format!("{CONTAINER}.slingosgifeature"));
    write_feature(&feature, NO_PROPERTY_INDEX_CLEANER);

    // S1 and #37's validator, loaded by the next start.
    let sling = boot(&volume, &feature);
    install_fixture_probes(PORT);
    ql_s1(PORT);
    write_validator(PORT);
    drop(sling);

    // Cases 1–37.
    let sling = boot(&volume, &feature);
    settle_and_pause_lanes(PORT);
    let cases = cases();
    let answers: Vec<OakAnswer> = oak_answers(PORT, &cases)
        .into_iter()
        .zip(&cases)
        .map(|(answer, case)| with_froe_caller(case, answer))
        .collect();
    drop(sling);
    let store = query_store_from_volume(&volume.name, "languages");

    // Case 38.
    let sling = boot(&volume, &feature);
    write_wide(PORT);
    settle_and_pause_lanes(PORT);
    let wide = wide_cases();
    let wide_answers = oak_answers(PORT, &wide);
    drop(sling);
    let wide_store = query_store_from_volume(&volume.name, "languages-wide");
    drop(volume);
    let _ = std::fs::remove_file(&feature);

    let reports: Vec<String> = [
        compare("languages", &store, &cases, &answers),
        compare("languages (wide)", &wide_store, &wide, &wide_answers),
    ]
    .into_iter()
    .flatten()
    .collect();
    assert!(reports.is_empty(), "{}", reports.join("\n\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_rows_give_their_types_and_nulls() {
        assert_eq!(
            json_row_types(
                r#"{"values":[{"type":"String","value":"a\"},{\"type\":\"x"},null,{"type":"Binary","value":{"base64":"AA=="}},{"type":"Long","value":3}]}"#
            ),
            Some(vec![
                Some("String".to_owned()),
                None,
                Some("Binary".to_owned()),
                Some("Long".to_owned()),
            ])
        );
        assert_eq!(json_row_types(r#"{"values":[]}"#), Some(Vec::new()));
        assert_eq!(json_row_types(r#"{"columns":["a"]}"#), None);
    }

    #[test]
    fn only_the_traversal_caller_is_replaced() {
        let answer = |message: &str| OakAnswer {
            failure: Some(Failure {
                stage: Stage::Execute,
                thrown: Thrown {
                    class: "java.lang.IllegalArgumentException".to_owned(),
                    message: Some(message.to_owned()),
                },
                causes: Vec::new(),
            }),
            ..OakAnswer::default()
        };
        let oak = "Traversal query (query without index): S; called by org.a.B.c; \
                   consider creating an index";
        let froe = "Traversal query (query without index): S; called by froe query; \
                    consider creating an index";
        let case = sql2("QL §14 #23", "S");
        assert_eq!(with_froe_caller(&case, answer(oak)), answer(froe));
        let other = sql2("QL §14 #24 (1)", "S");
        assert_eq!(with_froe_caller(&other, answer(oak)), answer(oak));
    }
}
