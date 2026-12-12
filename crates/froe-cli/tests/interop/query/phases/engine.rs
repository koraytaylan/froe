//! The `engine` query phase: QE §14 cases 1–45 and QI §8.1 cases 1–19, the
//! engine and the property, node-type and reference indexes, each compared
//! through the shared comparison ([`super::compare_case`]).
//!
//! Every statement runs twice, as QE §14's procedure asks: its rows, and
//! its `EXPLAIN` (the plan and statement row), unless it already starts
//! with `EXPLAIN` or `MEASURE`. Cases select `[jcr:path]` where the
//! specification's `SELECT *` would hide the rows' identity (module
//! documentation of [`super`]); the plan is the same, because columns take
//! no part in planning.
//!
//! # Stages
//!
//! Some cases need a store state others exclude, so the phase answers in
//! four stages on one volume. Each stage boots Sling, builds what it adds,
//! waits for the `async` lane, asks Oak, stops Sling and copies the store;
//! froe then answers that stage's cases on its copy at once, so a later
//! stage's failure loses no earlier report. Nothing changes the store
//! between Oak's answer and the copy but Sling itself.
//!
//! | Stage | Adds | Cases |
//! | --- | --- | --- |
//! | `before` | F6, built with every async lane paused | QE #43 before the counter samples F6 |
//! | `plain` | F1, F2, F4, F5, F6 settled, QI §8.1's store | QE #7 (no index on `kind`), QE #43 after |
//! | `indexed` | F3 | every other QE case but #42; QI §8.1 #1–#17 and #19 |
//! | `wide` | 110 000 nodes with `rl = 'k'` under a property index `qeReadLimit`; `/oak:index/nodetype` disabled | QE #42, QE #43 on a sampled subtree, QI §8.1 #18, QI §8.1 #15's disabled `nodetype` |
//!
//! **Choices where the specifications are silent:**
//!
//! * the counter's "before" is F6 built after every lane is paused
//!   (`IndexStatsMBean.pause`, [`pause_lanes`]), so the counter cannot
//!   sample it before the store is copied. Configuration cannot stop the
//!   `async` lane: Sling's `OakSlingRepositoryManager` registers it itself
//!   (`Oak.withAsyncIndexing("async", 5)`, read from the image's
//!   `org.apache.sling.jcr.oak.server` 1.4.4), whatever
//!   `AsyncIndexerService` is given;
//! * the counter samples at random (its `seed` differs per store), so after
//!   the lane F6's 1 200 children may or may not be sampled — both were
//!   observed. QE #43's sampled answer is therefore also taken on the
//!   `wide` stage's 110 000 children, and the phase checks that Oak gave
//!   the fallback before and a count there;
//! * QI §8.1 #12 runs on the fixture's own `ec` definition, whose
//!   `entryCount`/`keyCount` the builder sets (`fixtures.rs`), not by
//!   editing `foo`, which #1–#6 and #13–#15 need as built;
//! * QI §8.1 #18 and QE #42 share the `wide` store: 110 000 hits on one key
//!   make a store over 101 000 nodes;
//! * the elided statements of QE #9–#25 and #38–#40 are `SELECT [jcr:path]
//!   FROM [nt:base] WHERE …` (F2's cases) over `ISCHILDNODE('/content/qe/p')`
//!   where they only order or page.

use std::collections::BTreeSet;

use super::*;
use crate::lucene_reindex_lanes::pause_lanes;
use crate::query::fixtures::{
    build_wide, exists, install_fixture_probes, qe_f1, qe_f2, qe_f3, qe_f4, qe_f5, qe_f6,
    qi_property_indexes, wait_for_the_async_lane,
};

/// The phase's port and container; neither is shared with another phase.
const PORT: u16 = 8124;
const CONTAINER: &str = "froe-query-engine";

/// QE #43's statement.
const BIG: &str = "EXPLAIN SELECT * FROM [nt:base] WHERE ISDESCENDANTNODE('/content/qe/big')";

/// QE #43 on a subtree the counter has sampled: the `wide` stage's.
const SAMPLED: &str = "EXPLAIN SELECT * FROM [nt:base] WHERE ISDESCENDANTNODE('/content/qe/wide')";

/// QE #7 and #8's statement.
const KIND_X: &str = "SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x'";

/// The `wide` stage's store: [`WIDE_NODES`] children of [`WIDE`], each
/// `rl = 'k'`, indexed by `/oak:index/qeReadLimit`.
const WIDE: &str = "/content/qe/wide";
const WIDE_NODES: usize = 110_000;
const WIDE_BATCH: usize = 2500;

/// QE §14's statements on the `indexed` stage, F1–F6 with F3.
const QE_INDEXED: &[(&str, &str)] = &[
    (
        "QE §14 #1",
        "SELECT [jcr:path] FROM [nt:base] WHERE ISCHILDNODE('/content/qe/t')",
    ),
    (
        "QE §14 #2",
        "SELECT [jcr:path] FROM [nt:base] WHERE ISDESCENDANTNODE('/content/qe/t')",
    ),
    (
        "QE §14 #3",
        "SELECT [jcr:path] FROM [nt:base] WHERE ISSAMENODE('/content/qe/t/a')",
    ),
    (
        "QE §14 #4",
        "SELECT [jcr:path] FROM [nt:base] WHERE [jcr:path] = '/content/qe/t/zz'",
    ),
    (
        "QE §14 #5",
        "SELECT [jcr:path] FROM [sling:Folder] WHERE ISDESCENDANTNODE('/content/qe')",
    ),
    (
        "QE §14 #6",
        "SELECT [jcr:path] FROM [mix:referenceable] WHERE ISDESCENDANTNODE('/content')",
    ),
    ("QE §14 #8", KIND_X),
    (
        "QE §14 #9",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] IN ('y', 'x')",
    ),
    (
        "QE §14 #10",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x' OR [kind] = 'y'",
    ),
    (
        "QE §14 #11",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x' OR [num] = 3",
    ),
    (
        "QE §14 #12",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] IS NOT NULL",
    ),
    (
        "QE §14 #13 range",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] > 'w'",
    ),
    (
        "QE §14 #13 like",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] LIKE 'x%'",
    ),
    (
        "QE §14 #14",
        "SELECT [jcr:path] FROM [nt:base] WHERE [qeId] = 'id-07'",
    ),
    (
        "QE §14 #15",
        "SELECT [jcr:path] FROM [nt:base] WHERE [qeId] IN ('id-03', 'id-01', 'id-02')",
    ),
    (
        "QE §14 #16",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x' \
         AND ISDESCENDANTNODE('/content/qe/p')",
    ),
    (
        "QE §14 #17",
        "SELECT [jcr:path], [num] FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') \
         ORDER BY [num]",
    ),
    (
        "QE §14 #18",
        "SELECT [jcr:path], [num] FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') \
         ORDER BY [num] DESC",
    ),
    (
        "QE §14 #19",
        "SELECT [jcr:path], [title] FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') \
         ORDER BY [title]",
    ),
    (
        "QE §14 #20",
        "SELECT [jcr:path] FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') \
         ORDER BY [jcr:path] DESC",
    ),
    (
        "QE §14 #21",
        "SELECT [jcr:path], [kind], [num] FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') \
         ORDER BY [kind], [num] DESC",
    ),
    (
        "QE §14 #22",
        "SELECT DISTINCT [kind] FROM [nt:unstructured] WHERE ISCHILDNODE('/content/qe/p')",
    ),
    (
        "QE §14 #23 unordered",
        "SELECT [jcr:path] FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') \
         OPTION(LIMIT 5, OFFSET 3)",
    ),
    (
        "QE §14 #23 ordered",
        "SELECT [jcr:path], [num] FROM [nt:base] WHERE ISCHILDNODE('/content/qe/p') \
         ORDER BY [num] OPTION(LIMIT 5, OFFSET 3)",
    ),
    (
        "QE §14 #24",
        "EXPLAIN MEASURE SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x'",
    ),
    (
        "QE §14 #25",
        "MEASURE SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x'",
    ),
    (
        "QE §14 #28",
        "SELECT [jcr:path], [jcr:score] FROM [nt:unstructured] \
         WHERE ISDESCENDANTNODE('/content/qe/l') AND CONTAINS(*, 'alpha')",
    ),
    (
        "QE §14 #29",
        "SELECT [jcr:path], [jcr:score], [num] FROM [nt:unstructured] \
         WHERE ISDESCENDANTNODE('/content/qe/l') AND CONTAINS(*, 'alpha') ORDER BY [num]",
    ),
    (
        "QE §14 #30 descending",
        "SELECT [jcr:path], [jcr:score] FROM [nt:unstructured] \
         WHERE ISDESCENDANTNODE('/content/qe/l') AND CONTAINS(*, 'alpha') \
         ORDER BY [jcr:score] DESC",
    ),
    (
        "QE §14 #30 ascending",
        "SELECT [jcr:path], [jcr:score] FROM [nt:unstructured] \
         WHERE ISDESCENDANTNODE('/content/qe/l') AND CONTAINS(*, 'alpha') \
         ORDER BY [jcr:score]",
    ),
    (
        "QE §14 #31",
        "SELECT [jcr:path] FROM [nt:unstructured] WHERE [kind] = 'x' \
         AND ISDESCENDANTNODE('/content/qe/l')",
    ),
    (
        "QE §14 #32",
        "SELECT [jcr:path], [jcr:score], [rep:excerpt(text)] FROM [nt:unstructured] \
         WHERE ISDESCENDANTNODE('/content/qe/l') AND CONTAINS(*, 'alpha')",
    ),
    (
        "QE §14 #33",
        "SELECT [rep:spellcheck()] FROM [nt:base] WHERE SPELLCHECK('alpah')",
    ),
    (
        "QE §14 #34",
        "SELECT [jcr:path] FROM [sling:Folder] WHERE CONTAINS(*, 'x')",
    ),
    (
        "QE §14 #35",
        "SELECT a.[jcr:path], b.[jcr:path] FROM [nt:base] AS a \
         INNER JOIN [nt:base] AS b ON ISCHILDNODE(b, a) WHERE a.[jcr:path] = '/content/qe/t'",
    ),
    (
        "QE §14 #36",
        "SELECT a.[jcr:path], b.[jcr:path] FROM [nt:unstructured] AS a \
         LEFT OUTER JOIN [nt:unstructured] AS b ON a.[num] = b.[num] \
         WHERE ISCHILDNODE(a, '/content/qe/p')",
    ),
    (
        "QE §14 #37",
        "SELECT a.[jcr:path], b.[jcr:path] FROM [nt:unstructured] AS a \
         RIGHT OUTER JOIN [nt:unstructured] AS b ON a.[num] = b.[num] \
         WHERE ISCHILDNODE(a, '/content/qe/p')",
    ),
    (
        "QE §14 #38 union",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x' \
         UNION SELECT [jcr:path] FROM [nt:base] WHERE [num] = 3",
    ),
    (
        "QE §14 #38 union all",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x' \
         UNION ALL SELECT [jcr:path] FROM [nt:base] WHERE [num] = 3",
    ),
    (
        "QE §14 #39",
        "SELECT [jcr:path], [num] FROM [nt:base] WHERE [kind] = 'x' \
         UNION SELECT [jcr:path], [num] FROM [nt:base] WHERE [num] = 3 ORDER BY [num]",
    ),
    (
        "QE §14 #40 name",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x' OPTION(INDEX NAME qeKind)",
    ),
    (
        "QE §14 #40 tag",
        "SELECT [jcr:path] FROM [nt:base] WHERE [kind] = 'x' OPTION(INDEX TAG nope)",
    ),
    (
        "QE §14 #41",
        "SELECT [jcr:path] FROM [nt:base] OPTION(TRAVERSAL FAIL)",
    ),
    (
        "QE §14 #44",
        "SELECT [jcr:path] FROM [nt:base] WHERE ISDESCENDANTNODE('/oak:index/qeKind')",
    ),
];

/// QI §8.1's statements on the `indexed` stage, without the bound
/// reference cases (#17, [`qi_references`]).
const QI_INDEXED: &[(&str, &str)] = &[
    (
        "QI §8.1 #1",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] = 'x'",
    ),
    (
        "QI §8.1 #2 x, y",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] IN ('x', 'y')",
    ),
    (
        "QI §8.1 #2 y, x",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] IN ('y', 'x')",
    ),
    (
        "QI §8.1 #3",
        "SELECT [jcr:path], [foo] FROM [nt:base] WHERE [foo] IN ('x', 'y') \
         AND ISDESCENDANTNODE('/content/t1')",
    ),
    (
        "QI §8.1 #4 empty",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] = ''",
    ),
    (
        "QI §8.1 #4 not null",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] IS NOT NULL",
    ),
    (
        "QI §8.1 #5 null",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] IS NULL \
         AND ISDESCENDANTNODE('/content/t1/c')",
    ),
    (
        "QI §8.1 #5 like",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] LIKE 'x%'",
    ),
    (
        "QI §8.1 #5 range",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] > 'a'",
    ),
    (
        "QI §8.1 #6",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] = 'x' \
         AND ISDESCENDANTNODE('/content/t1/a')",
    ),
    (
        "QI §8.1 #6 missing",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] = 'x' \
         AND ISDESCENDANTNODE('/content/t1/nope')",
    ),
    (
        "QI §8.1 #7 unrestricted",
        "SELECT [jcr:path] FROM [nt:base] WHERE [bar] = 'v'",
    ),
    (
        "QI §8.1 #7 included",
        "SELECT [jcr:path] FROM [nt:base] WHERE [bar] = 'v' \
         AND ISDESCENDANTNODE('/content/inc')",
    ),
    (
        "QI §8.1 #7 wider",
        "SELECT [jcr:path] FROM [nt:base] WHERE [bar] = 'v' AND ISDESCENDANTNODE('/content')",
    ),
    (
        "QI §8.1 #7 excluded",
        "SELECT [jcr:path] FROM [nt:base] WHERE [barx] = 'v' \
         AND ISDESCENDANTNODE('/content/inc')",
    ),
    (
        "QI §8.1 #8 declared",
        "SELECT [jcr:path] FROM [nt:unstructured] WHERE [dfoo] = 'x'",
    ),
    (
        "QI §8.1 #8 base",
        "SELECT [jcr:path] FROM [nt:base] WHERE [dfoo] = 'x'",
    ),
    (
        "QI §8.1 #8 relative declared",
        "SELECT [jcr:path] FROM [nt:unstructured] WHERE [jcr:content/dfoo] = 'x'",
    ),
    (
        "QI §8.1 #8 relative",
        "SELECT [jcr:path] FROM [nt:base] WHERE [jcr:content/foo] = 'x'",
    ),
    (
        "QI §8.1 #9 equal",
        "SELECT [jcr:path] FROM [nt:base] WHERE [uid] = 'a'",
    ),
    (
        "QI §8.1 #9 in",
        "SELECT [jcr:path] FROM [nt:base] WHERE [uid] IN ('a', 'b', 'c')",
    ),
    (
        "QI §8.1 #9 not null",
        "SELECT [jcr:path] FROM [nt:base] WHERE [uid] IS NOT NULL",
    ),
    (
        "QI §8.1 #10 matching",
        "SELECT [jcr:path] FROM [nt:base] WHERE [vp] = 'abc'",
    ),
    (
        "QI §8.1 #10 not matching",
        "SELECT [jcr:path] FROM [nt:base] WHERE [vp] = 'zzz'",
    ),
    (
        "QI §8.1 #10 not null",
        "SELECT [jcr:path] FROM [nt:base] WHERE [vp] IS NOT NULL",
    ),
    (
        "QI §8.1 #10 included prefix",
        "SELECT [jcr:path] FROM [nt:base] WHERE [vip] LIKE 'abc%'",
    ),
    (
        "QI §8.1 #10 wider prefix",
        "SELECT [jcr:path] FROM [nt:base] WHERE [vip] LIKE 'a%'",
    ),
    (
        "QI §8.1 #11",
        "SELECT [jcr:path] FROM [nt:base] WHERE [deep] = 'k'",
    ),
    (
        "QI §8.1 #12 equal",
        "SELECT [jcr:path] FROM [nt:base] WHERE [ec] = 'x'",
    ),
    (
        "QI §8.1 #12 not null",
        "SELECT [jcr:path] FROM [nt:base] WHERE [ec] IS NOT NULL",
    ),
    (
        "QI §8.1 #13",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] = 'y'",
    ),
    (
        "QI §8.1 #14 name",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] = 'x' OPTION(INDEX NAME b)",
    ),
    (
        "QI §8.1 #14 tag",
        "SELECT [jcr:path] FROM [nt:base] WHERE [tg] = 'x' OPTION(INDEX TAG t)",
    ),
    (
        "QI §8.1 #14 policy tag",
        "SELECT [jcr:path] FROM [nt:base] WHERE [tg] = 'x' OPTION(INDEX TAG t2)",
    ),
    (
        "QI §8.1 #14 untagged",
        "SELECT [jcr:path] FROM [nt:base] WHERE [tg] = 'x'",
    ),
    (
        "QI §8.1 #15 disabled",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] = 'x' OPTION(INDEX NAME off)",
    ),
    (
        "QI §8.1 #15 ordered",
        "SELECT [jcr:path] FROM [nt:base] WHERE [foo] = 'x' OPTION(INDEX NAME ord)",
    ),
    ("QI §8.1 #16", "SELECT [jcr:path] FROM [nt:folder]"),
    (
        "QI §8.1 #16 mixin",
        "SELECT [jcr:path] FROM [mix:referenceable]",
    ),
    (
        "QI §8.1 #19 function",
        "SELECT [jcr:path] FROM [nt:base] WHERE LOWER([foo]) = 'x'",
    ),
    (
        "QI §8.1 #19 path",
        "SELECT [jcr:path] FROM [nt:base] WHERE [jcr:path] = '/content/t1/a'",
    ),
];

/// The `wide` stage's statements.
const WIDE_CASES: &[(&str, &str)] = &[
    ("QE §14 #42", "SELECT [jcr:path] FROM [nt:base]"),
    (
        "QI §8.1 #18",
        "SELECT [jcr:path] FROM [nt:base] WHERE [rl] = 'k'",
    ),
    ("QI §8.1 #15 nodetype", "SELECT * FROM [nt:unstructured]"),
    (
        "QI §8.1 #15 nodetype rows",
        "SELECT [jcr:path] FROM [nt:folder] WHERE ISDESCENDANTNODE('/content/t1')",
    ),
];

/// A string that lives as long as the test, for the cases' borrowed text.
fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// Whether the statement is itself an `EXPLAIN` or `MEASURE`.
fn explains_itself(statement: &str) -> bool {
    let head = statement.trim_start().to_ascii_lowercase();
    head.starts_with("explain") || head.starts_with("measure")
}

/// The cases one statement makes: its rows and, unless it explains or
/// measures itself, its `EXPLAIN`.
fn cases_of(name: &'static str, query: ProbeQuery<'static>) -> Vec<QueryCase<'static>> {
    let mut cases = vec![QueryCase::new(name, query.clone())];
    if !explains_itself(query.statement) {
        let mut explain = query;
        explain.statement = leak(format!("explain {}", explain.statement));
        explain.mode = Mode::Explain;
        cases.push(QueryCase::new(leak(format!("{name} EXPLAIN")), explain));
    }
    cases
}

/// [`cases_of`] for each JCR-SQL2 statement in `list`.
fn sql2_cases(list: &[(&'static str, &'static str)]) -> Vec<QueryCase<'static>> {
    list.iter()
        .flat_map(|&(name, statement)| cases_of(name, ProbeQuery::sql2(statement)))
        .collect()
}

/// A referenceable node's `jcr:uuid`, from Oak's node store.
fn uuid(port: u16, path: &str) -> &'static str {
    let mut answers = oak_read(port, &[(path.to_owned(), "jcr:uuid".to_owned())]);
    let id = answers
        .pop()
        .flatten()
        .and_then(|mut values| values.pop())
        .unwrap_or_else(|| panic!("{path} has no jcr:uuid"));
    leak(id)
}

/// QE #26 and #27: F4's referrers by a literal identifier.
fn qe_references(port: u16) -> Vec<QueryCase<'static>> {
    let id = uuid(port, "/content/qe/r/target");
    let statements = [
        (
            "QE §14 #26",
            format!("SELECT [jcr:path] FROM [nt:base] WHERE PROPERTY([ref], 'Reference') = '{id}'"),
        ),
        (
            "QE §14 #27",
            format!("SELECT [jcr:path] FROM [nt:base] WHERE PROPERTY(*, 'WeakReference') = '{id}'"),
        ),
    ];
    statements
        .into_iter()
        .flat_map(|(name, statement)| cases_of(name, ProbeQuery::sql2(leak(statement))))
        .collect()
}

/// QI §8.1 #17: `/content/r`'s referrers, the identifier bound as `$uuid`.
fn qi_references(port: u16) -> Vec<QueryCase<'static>> {
    let id = uuid(port, "/content/r/target");
    [
        (
            "QI §8.1 #17 any",
            "SELECT [jcr:path] FROM [nt:base] WHERE PROPERTY([*], 'Reference') = $uuid",
        ),
        (
            "QI §8.1 #17 named",
            "SELECT [jcr:path] FROM [nt:base] WHERE PROPERTY([ref2], 'Reference') = $uuid",
        ),
        (
            "QI §8.1 #17 weak",
            "SELECT [jcr:path] FROM [nt:base] WHERE PROPERTY([*], 'WeakReference') = $uuid",
        ),
    ]
    .into_iter()
    .flat_map(|(name, statement)| {
        cases_of(name, ProbeQuery::sql2(statement).bind("uuid", "String", id))
    })
    .collect()
}

/// QE #45, in `XPath`.
fn qe_xpath() -> Vec<QueryCase<'static>> {
    cases_of(
        "QE §14 #45",
        ProbeQuery::sql2("/jcr:root/content/qe/p/*[@kind = 'x'] order by @num")
            .in_language(Language::XPath),
    )
}

/// What one stage left to compare: its cases, Oak's answers, and the
/// store copied after them.
struct Answered {
    stage: &'static str,
    cases: Vec<QueryCase<'static>>,
    answers: Vec<OakAnswer>,
    store: PathBuf,
}

/// Boots Sling on `volume` with `configurations` and waits for it.
fn boot(stage: &str, volume: &PodmanVolume, configurations: &str) -> PodmanContainer {
    let feature = work_root().join(format!("{CONTAINER}-{stage}.slingosgifeature"));
    write_feature(&feature, configurations);
    let sling = PodmanContainer::run_detached_with_feature(CONTAINER, PORT, &volume.name, &feature);
    // The phase's first boot installs all of Sling's content, which on a
    // host loaded by other suites outlasts the shared readiness deadline:
    // wait for the console first, then for every bundle.
    let deadline = Instant::now() + BOOT_WAIT;
    while !console_answers() {
        assert!(
            Instant::now() < deadline,
            "Sling's console never answered at :{PORT} within {BOOT_WAIT:?}"
        );
        std::thread::sleep(Duration::from_secs(5));
    }
    wait_for_sling(PORT, CONTAINER);
    sling
}

/// [`boot`] on a volume whose probes are installed: also waits until the
/// edit and lane probes answer as scripts. Right after a restart Sling can
/// report every bundle active while the scripts' resource type does not yet
/// resolve, and its POST servlet then answers a probe with an HTML page.
fn reboot(stage: &str, volume: &PodmanVolume) -> PodmanContainer {
    let sling = boot(stage, volume, NO_PROPERTY_INDEX_CLEANER);
    // Oak's lane services can also come and go while Sling settles, so the
    // probes must answer through a run of consecutive checks.
    let deadline = Instant::now() + BOOT_WAIT;
    let mut answered = 0;
    while answered < PROBE_CHECKS {
        answered = if probes_answer() { answered + 1 } else { 0 };
        assert!(
            Instant::now() < deadline,
            "the probes did not answer steadily within {BOOT_WAIT:?}"
        );
        std::thread::sleep(Duration::from_secs(5));
    }
    sling
}

/// How many consecutive checks, five seconds apart, [`reboot`] needs.
const PROBE_CHECKS: u32 = 6;

/// Whether the edit probe reads a property and the lane probe lists the
/// `async` lane.
fn probes_answer() -> bool {
    let read = format!("read={}\t{}", base64(b"/"), base64(b"jcr:primaryType"));
    let edit = Command::new("curl")
        .args(["-s", "--max-time", "60", "-u", "admin:admin"])
        .args([
            "--data-urlencode",
            "_charset_=UTF-8",
            "--data-urlencode",
            &read,
        ])
        .arg(format!("http://localhost:{PORT}{EDIT_RESOURCE}.html"))
        .output()
        .is_ok_and(|output| {
            String::from_utf8_lossy(&output.stdout)
                .trim_start()
                .starts_with("value")
        });
    let lane = Command::new("curl")
        .args(["-s", "--max-time", "60", "-u", "admin:admin"])
        .arg(format!(
            "http://localhost:{PORT}/content/froe-lane-probe.html?action=status"
        ))
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains("lane\tasync\t"));
    edit && lane
}

/// How long [`boot`] waits for the console before the shared readiness
/// check.
const BOOT_WAIT: Duration = Duration::from_secs(1200);

/// Whether Sling's bundle list answers 200.
fn console_answers() -> bool {
    Command::new("curl")
        .args(["-s", "--max-time", "20", "-o", "/dev/null"])
        .args(["-w", "%{http_code}", "-u", "admin:admin"])
        .arg(format!(
            "http://localhost:{PORT}/system/console/bundles.json"
        ))
        .output()
        .is_ok_and(|output| output.stdout == b"200")
}

/// Pauses every lane, asks Oak every case of a stage, stops Sling and
/// copies the store.
fn answer(
    stage: &'static str,
    sling: PodmanContainer,
    volume: &PodmanVolume,
    cases: Vec<QueryCase<'static>>,
) -> Answered {
    // The lane wait's own last nudge is still unindexed: a cycle indexing
    // it while Oak answers would change Lucene's `maxDoc` (and so scores)
    // between Oak's answer and the copy. Paused, nothing indexes until
    // this Sling stops.
    pause_lanes(PORT);
    eprintln!("  engine stage {stage}: {} cases through Oak", cases.len());
    let answers = oak_answers(PORT, &cases);
    drop(sling);
    let store = query_store_from_volume(&volume.name, &format!("engine-{stage}"));
    Answered {
        stage,
        cases,
        answers,
        store,
    }
}

/// Applies probe lines, which Oak must save.
fn apply(lines: &[String]) {
    if let Some(refusal) = oak_run(PORT, &lines.join("\n")).refusal {
        panic!("Oak refused an engine-phase batch: {refusal}");
    }
}

/// `add-node` for an `nt:unstructured` `path`.
fn add_node(path: &str) -> String {
    probe_line("add-node", &[path, "nt:unstructured"])
}

/// `set` of a single STRING (`1`) or multi-valued NAME (`7`) property.
fn set(path: &str, name: &str, code: &str, values: &[&str]) -> String {
    let multiple = if code == "7" { "1" } else { "0" };
    let mut fields = vec![path, name, code, multiple];
    fields.extend_from_slice(values);
    probe_line("set", &fields)
}

/// `/content/qe`, which F1–F6 share, before F6 is built alone.
fn ensure_qe() {
    if !exists(PORT, "/content/qe") {
        apply(&[add_node("/content/qe")]);
    }
}

/// The `wide` stage's content: `qeReadLimit` first, so Oak's synchronous
/// editor indexes every node, then the nodes in saves of [`WIDE_BATCH`].
fn build_read_limit_store() {
    let definition = "/oak:index/qeReadLimit";
    if !exists(PORT, definition) {
        apply(&[
            probe_line("add-node", &[definition, "oak:QueryIndexDefinition"]),
            set(definition, "type", "1", &["property"]),
            set(definition, "propertyNames", "7", &["rl"]),
        ]);
    }
    if !exists(PORT, WIDE) {
        apply(&[add_node(WIDE)]);
    }
    for start in (0..WIDE_NODES).step_by(WIDE_BATCH) {
        let end = (start + WIDE_BATCH).min(WIDE_NODES);
        if exists(PORT, &format!("{WIDE}/w{:06}", end - 1)) {
            continue;
        }
        let lines: Vec<String> = (start..end)
            .flat_map(|index| {
                let path = format!("{WIDE}/w{index:06}");
                [add_node(&path), set(&path, "rl", "1", &["k"])]
            })
            .collect();
        apply(&lines);
    }
}

/// The plan text of the single `EXPLAIN` row of the case `name`.
fn plan_of(stages: &[Answered], name: &str) -> String {
    let (stage, index) = stages
        .iter()
        .find_map(|stage| {
            let index = stage.cases.iter().position(|case| case.name == name)?;
            Some((stage, index))
        })
        .unwrap_or_else(|| panic!("no case {name}"));
    let answer = &stage.answers[index];
    answer
        .rows
        .first()
        .and_then(|row| row.first().cloned().flatten())
        .map_or_else(
            || panic!("{name}: Oak gave no plan: {answer:?}"),
            |cell| cell.text,
        )
}

/// Runs `froe query` for each of a stage's cases on its store, as soon as
/// the store is copied, and adds a report for each that differs from Oak;
/// each report is also printed, so a later stage's failure loses none.
fn compare_stage(stage: &Answered, failures: &mut Vec<String>) {
    for (case, oak) in stage.cases.iter().zip(&stage.answers) {
        let froe = froe_query(&stage.store, None, &case.query);
        let verdict = compare_case(case, oak, &froe);
        let shown = if verdict.is_ok() { "same" } else { "DIFFERENT" };
        eprintln!("  engine/{} {}: {shown}", stage.stage, case.name);
        if let Err(report) = verdict {
            eprintln!("{report}\n");
            failures.push(report);
        }
    }
}

/// The specification cases the stages compared, by citation, so none is
/// left out: QE §14 #1–#45 and QI §8.1 #1–#19.
fn missing(stages: &[Answered]) -> Vec<String> {
    let seen: BTreeSet<String> = stages
        .iter()
        .flat_map(|stage| &stage.cases)
        .map(|case| case.name.split(' ').take(3).collect::<Vec<_>>().join(" "))
        .collect();
    (1..=45)
        .map(|number| format!("QE §14 #{number}"))
        .chain((1..=19).map(|number| format!("QI §8.1 #{number}")))
        .filter(|name| !seen.contains(name))
        .collect()
}

/// QE §14 1–45 and QI §8.1 1–19 against Oak in the pinned image.
#[test]
#[ignore = "requires podman and the pinned apache/sling image"]
pub(crate) fn query_engine() {
    let volume = PodmanVolume::new(&format!("{CONTAINER}-volume"));
    bootstrap_volume(&format!("{CONTAINER}-bootstrap"), PORT, &volume.name);
    let mut stages = Vec::new();
    let mut failures = Vec::new();

    // `before`: F6 built with every lane paused, so the counter has not
    // sampled it; the pause ends with this Sling.
    let sling = boot("before", &volume, NO_PROPERTY_INDEX_CLEANER);
    install_fixture_probes(PORT);
    pause_lanes(PORT);
    ensure_qe();
    build_wide(PORT, "/content/qe/big", "c", 1200);
    let before = cases_of("QE §14 #43 before", ProbeQuery::sql2(BIG).explain());
    stages.push(answer("before", sling, &volume, before));
    compare_stage(&stages[0], &mut failures);

    // `plain`: every fixture but F3, settled.
    let sling = reboot("plain", &volume);
    for build in [qe_f1, qe_f2, qe_f4, qe_f5, qe_f6, qi_property_indexes] {
        build(PORT);
    }
    let mut plain = cases_of("QE §14 #7", ProbeQuery::sql2(KIND_X));
    plain.extend(cases_of(
        "QE §14 #43 after",
        ProbeQuery::sql2(BIG).explain(),
    ));
    stages.push(answer("plain", sling, &volume, plain));
    compare_stage(&stages[1], &mut failures);

    // `indexed`: F3's property indexes over F2.
    let sling = reboot("indexed", &volume);
    qe_f3(PORT);
    let mut indexed = sql2_cases(QE_INDEXED);
    indexed.extend(qe_references(PORT));
    indexed.extend(qe_xpath());
    indexed.extend(sql2_cases(QI_INDEXED));
    indexed.extend(qi_references(PORT));
    stages.push(answer("indexed", sling, &volume, indexed));
    compare_stage(&stages[2], &mut failures);

    // `wide`: the read limits, a subtree the counter has sampled, and the
    // disabled `nodetype` definition.
    let sling = reboot("wide", &volume);
    build_read_limit_store();
    apply(&[set("/oak:index/nodetype", "type", "1", &["disabled"])]);
    wait_for_the_async_lane(PORT);
    let mut wide = sql2_cases(WIDE_CASES);
    wide.extend(cases_of(
        "QE §14 #43 sampled",
        ProbeQuery::sql2(SAMPLED).explain(),
    ));
    stages.push(answer("wide", sling, &volume, wide));
    compare_stage(&stages[3], &mut failures);
    drop(volume);

    // Every specification case was compared, and #43 reached both of the
    // counter's answers in Oak: the fallback and a sampled count.
    let missing = missing(&stages);
    if !missing.is_empty() {
        failures.push(format!("cases not compared: {missing:?}"));
    }
    let fallback = "estimatedEntries: 2000.0";
    let before = plan_of(&stages, "QE §14 #43 before");
    let sampled = plan_of(&stages, "QE §14 #43 sampled");
    if !before.contains(fallback) || sampled.contains(fallback) {
        failures.push(format!(
            "QE §14 #43 did not reach both counter answers: before {before:?}, \
             sampled {sampled:?}"
        ));
    }
    let total: usize = stages.iter().map(|stage| stage.cases.len()).sum();
    assert!(
        failures.is_empty(),
        "engine: {} of {total} cases differ from Oak\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    for stage in &stages {
        if let Some(copy) = stage.store.parent() {
            let _ = std::fs::remove_dir_all(copy);
        }
    }
}
