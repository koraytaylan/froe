//! The `scoring` query phase: QI §8.4 cases 1–15, Lucene scoring, ties,
//! paging and sorting, each compared through the shared comparison
//! ([`super::compare_case`]).
//!
//! Every case selects `jcr:path` and `jcr:score` (and the column the case
//! is about), so rows, their order and every score are compared as Oak's
//! `Double.toString`, and is followed by a second case named `… explain`,
//! its `EXPLAIN` row, so both sides are seen to plan the same index and
//! build the same `luceneQuery`. Each statement keeps to its definition's
//! `includedPaths` with `ISDESCENDANTNODE`, without which Oak plans none
//! of them on it (QI §3.2).
//!
//! # Two stores
//!
//! - **Store A** is 1316's [`qi_scoring`] fixture after its first async
//!   cycle: one segment, nothing deleted. It answers every case but #2, #3,
//!   the second half of #8 and #13.
//! - **Store B** is store A after [`qi_scoring_second_segment`] (a second
//!   cycle, so a second segment holding `c3` and `c4`) and
//!   [`qi_scoring_delete`] (`s2` deleted without a reindex, so the first
//!   segment keeps it as a deleted document): the staged fixture of #2 and
//!   #3. On the same boot, before those, the phase builds `scoringWide`
//!   (below) for #8's large index and #13.
//!
//! Before Oak answers, the lanes have indexed every write and are paused,
//! and the copied store must still name the paused checkpoint
//! ([`lucene_reindex_lanes::lanes_moved_after_the_pause`]), so Oak and
//! froe read the same index.
//!
//! # The variant built here
//!
//! `scoringWide`, confined to `/content/scw` by `includedPaths` so it
//! changes no statistic of `scoring`:
//!
//! - **#8's large index.** `CONSTANT_SCORE_AUTO_REWRITE` keeps the Boolean
//!   rewrite only while the visited terms' summed `docFreq` stays below
//!   `(int) (0.001 * maxDoc)` (QI §5.6.1). At 1000 documents that cutoff is
//!   1, so one matching document already takes the filter path, as on the
//!   small index; [`WIDE_FILLERS`] documents make it 4, so `app*`'s two
//!   terms of one document each take the Boolean path.
//! - **#13.** `nv` is `ordered` with no `type`, and its values are LONGs:
//!   Oak writes NUMERIC doc values (the value's own type,
//!   `LuceneDocumentMaker`), while the sort is `STRING` (the definition has
//!   no type and the order entry is `UNDEFINED`, QI §5.7.2), so `FieldCache`
//!   throws its "Type mismatch" inside `loadDocs` (QI §5.7.3).

use super::*;

use fixtures::{
    install_fixture_probes, qi_scoring, qi_scoring_delete, qi_scoring_second_segment,
    wait_for_the_async_lane,
};

/// The phase's name, as every report names it.
const PHASE: &str = "scoring";

/// The phase's Sling port, used by no other phase.
const PORT: u16 = 8150;

/// The phase's container; one at a time, booted twice.
const CONTAINER: &str = "froe-query-scoring";

/// `scoringWide`'s filler documents: enough that `(int) (0.001 * maxDoc)`
/// is 4 (module docs).
const WIDE_FILLERS: usize = 4000;

/// The `IN` list of #14: one more value than `booleanClauseLimit`.
const IN_VALUES: usize = 1025;

// --- Building through the edit probe ---

/// Edit-probe lines one JCR save applies.
#[derive(Default)]
struct Lines(Vec<String>);

impl Lines {
    /// `path` as a `primary_type` node with `properties`: `name=value` a
    /// `STRING`, `name=Type:value` typed (`Long`, `Boolean`), `name=String[]:a|b`
    /// multi-valued, a bare `name` a `Boolean` `true`.
    fn node(&mut self, path: &str, primary_type: &str, properties: &[&str]) -> &mut Self {
        self.0.push(probe_line("add-node", &[path, primary_type]));
        for property in properties {
            let (name, value) = property
                .split_once('=')
                .unwrap_or((property, "Boolean:true"));
            let (code, multiple, text) = match value.split_once(':') {
                Some(("Long", text)) => ("3", false, text),
                Some(("Boolean", text)) => ("6", false, text),
                Some(("String[]", text)) => ("1", true, text),
                _ => ("1", false, value),
            };
            let mut fields = vec![path, name, code, if multiple { "1" } else { "0" }];
            if multiple {
                fields.extend(text.split('|'));
            } else {
                fields.push(text);
            }
            self.0.push(probe_line("set", &fields));
        }
        self
    }

    /// Saves the lines in one JCR session; Oak must accept them.
    fn apply(&self, port: u16) {
        if let Some(refusal) = oak_run(port, &self.0.join("\n")).refusal {
            panic!("Oak refused the scoring phase's batch: {refusal}");
        }
    }
}

/// `scoringWide` and `/content/scw` (module docs), in one save.
fn build_wide_variant(port: u16) {
    let mut lines = Lines::default();
    let root = "/oak:index/scoringWide";
    lines
        .node(
            root,
            "oak:QueryIndexDefinition",
            &[
                "type=lucene",
                "compatVersion=Long:2",
                "async=async",
                "evaluatePathRestrictions",
                "includedPaths=String[]:/content/scw",
            ],
        )
        .node(&format!("{root}/indexRules"), "nt:unstructured", &[])
        .node(
            &format!("{root}/indexRules/nt:unstructured"),
            "nt:unstructured",
            &[],
        );
    let properties = format!("{root}/indexRules/nt:unstructured/properties");
    lines
        .node(&properties, "nt:unstructured", &[])
        .node(
            &format!("{properties}/text"),
            "nt:unstructured",
            &["name=text", "analyzed", "nodeScopeIndex"],
        )
        .node(
            &format!("{properties}/nv"),
            "nt:unstructured",
            &["name=nv", "propertyIndex", "ordered"],
        );
    lines
        .node("/content/scw", "nt:unstructured", &[])
        .node(
            "/content/scw/w1",
            "nt:unstructured",
            &["text=application note"],
        )
        .node("/content/scw/w2", "nt:unstructured", &["text=apply note"])
        .node(
            "/content/scw/v1",
            "nt:unstructured",
            &["text=sortable", "nv=Long:3"],
        )
        .node(
            "/content/scw/v2",
            "nt:unstructured",
            &["text=sortable", "nv=Long:-1"],
        )
        .node("/content/scw/v3", "nt:unstructured", &["text=sortable"]);
    for index in 0..WIDE_FILLERS {
        lines.node(
            &format!("/content/scw/f{index:04}"),
            "nt:unstructured",
            &["text=filler"],
        );
    }
    lines.apply(port);
}

/// Every definition of `definitions` has been indexed by the lane.
fn assert_indexed(port: u16, definitions: &[&str]) {
    let items: Vec<(String, String)> = definitions
        .iter()
        .map(|name| {
            (
                format!("/oak:index/{name}"),
                ":status/lastUpdated".to_owned(),
            )
        })
        .collect();
    for (item, status) in items.iter().zip(oak_read(port, &items)) {
        assert!(
            status.is_some(),
            "the async lane has not indexed {}",
            item.0
        );
    }
}

// --- The cases ---

/// One case before borrowing.
struct OwnedCase {
    name: String,
    statement: String,
    explain: bool,
    window: (Option<i64>, Option<i64>),
}

/// A list of cases under construction.
#[derive(Default)]
struct Cases(Vec<OwnedCase>);

impl Cases {
    /// The rows of `statement`, a JCR-SQL2 statement, and its `EXPLAIN`.
    fn sql2(&mut self, name: &str, statement: &str) -> &mut Self {
        self.windowed(name, statement, None, None)
    }

    /// As [`Self::sql2`], with `Query.setLimit` and `Query.setOffset`.
    fn windowed(
        &mut self,
        name: &str,
        statement: &str,
        limit: Option<i64>,
        offset: Option<i64>,
    ) -> &mut Self {
        self.0.push(OwnedCase {
            name: name.to_owned(),
            statement: statement.to_owned(),
            explain: false,
            window: (limit, offset),
        });
        self.0.push(OwnedCase {
            name: format!("{name} explain"),
            statement: format!("EXPLAIN {statement}"),
            explain: true,
            window: (limit, offset),
        });
        self
    }

    fn borrow(&self) -> Vec<QueryCase<'_>> {
        self.0
            .iter()
            .map(|case| {
                let query = ProbeQuery::sql2(&case.statement).window(case.window.0, case.window.1);
                let query = if case.explain { query.explain() } else { query };
                QueryCase::new(&case.name, query)
            })
            .collect()
    }
}

/// `SELECT [jcr:path], [jcr:score]` and `columns` over the `nt:unstructured`
/// nodes under `root` that match `condition`, then `rest`.
fn select(columns: &str, root: &str, condition: &str, rest: &str) -> String {
    format!(
        "SELECT [jcr:path], [jcr:score]{columns} FROM [nt:unstructured] AS s \
         WHERE ISDESCENDANTNODE(s, '{root}') AND {condition}{rest}"
    )
}

/// Under `scoring`'s `/content/sc`.
fn sc(condition: &str) -> String {
    select("", "/content/sc", condition, "")
}

/// Under `scoringWide`'s `/content/scw`.
fn scw(condition: &str) -> String {
    select("", "/content/scw", condition, "")
}

/// Store A's cases.
fn first_cycle_cases(cases: &mut Cases) {
    let apple = sc("CONTAINS(s.*, 'apple')");
    cases.sql2("QI §8.4 #1", &apple);
    cases.sql2("QI §8.4 #4", &sc("CONTAINS(s.*, 'pear OR plum')"));
    cases.sql2(
        "QI §8.4 #5",
        &sc("CONTAINS(s.*, 'pear OR plum') AND s.[kind] = 'k'"),
    );
    cases.sql2("QI §8.4 #6 terms", &sc("CONTAINS(s.*, 'red green')"));
    cases.sql2("QI §8.4 #6 phrase", &sc("CONTAINS(s.*, '\"red green\"')"));
    cases.sql2(
        "QI §8.4 #7",
        &select("", "/content/sc/deep", "CONTAINS(s.*, 'apple')", ""),
    );
    cases.sql2("QI §8.4 #8 small", &sc("CONTAINS(s.*, 'app*')"));
    cases.sql2(
        "QI §8.4 #8 small conjunction",
        &sc("CONTAINS(s.*, 'app* orchard')"),
    );
    cases.sql2("QI §8.4 #9", &sc("s.[dp] IS NOT NULL"));
    let sorted = "CONTAINS(s.*, 'sorted')";
    for (property, name) in [("title", "#10"), ("n", "#11 long"), ("d", "#11 double")] {
        for direction in ["ASC", "DESC"] {
            cases.sql2(
                &format!("QI §8.4 {name} {direction}"),
                &select(
                    &format!(", s.[{property}]"),
                    "/content/sc",
                    sorted,
                    &format!(" ORDER BY s.[{property}] {direction}"),
                ),
            );
        }
    }
    let banana = sc("CONTAINS(s.*, 'banana')");
    cases.sql2("QI §8.4 #12", &banana);
    cases.windowed("QI §8.4 #12 window", &banana, Some(70), Some(45));
    let values: Vec<String> = std::iter::once("'k'".to_owned())
        .chain((1..IN_VALUES).map(|index| format!("'v{index}'")))
        .collect();
    cases.sql2(
        "QI §8.4 #14",
        &sc(&format!("s.[kind] IN ({})", values.join(", "))),
    );
    cases.sql2(
        "QI §8.4 #15",
        &select(
            ", [oak:scoreExplanation]",
            "/content/sc",
            "CONTAINS(s.*, 'apple')",
            "",
        ),
    );
}

/// Store B's cases.
fn staged_cases(cases: &mut Cases) {
    cases.sql2("QI §8.4 #2", &sc("CONTAINS(s.*, 'apple')"));
    cases.sql2("QI §8.4 #3", &sc("CONTAINS(s.*, 'cherry')"));
    cases.sql2("QI §8.4 #8 large", &scw("CONTAINS(s.*, 'app*')"));
    cases.sql2(
        "QI §8.4 #8 large conjunction",
        &scw("CONTAINS(s.*, 'app* note')"),
    );
    cases.sql2(
        "QI §8.4 #13",
        &select(
            ", s.[nv]",
            "/content/scw",
            "CONTAINS(s.*, 'sortable')",
            " ORDER BY s.[nv]",
        ),
    );
}

// --- Running ---

/// Boots the phase's Sling on `volume` with the cleaner switched off and
/// the fixture probes installed.
fn boot(volume: &PodmanVolume, feature: &Path) -> PodmanContainer {
    let sling = PodmanContainer::run_detached_with_feature(CONTAINER, PORT, &volume.name, feature);
    wait_for_sling(PORT, CONTAINER);
    // The lane probe answers the wait below; installing again is harmless.
    install_fixture_probes(PORT);
    // Sling answers before Oak registers its lanes' MBean.
    let deadline = Instant::now() + Duration::from_secs(300);
    while !lucene_reindex_lanes::reference_checkpoints(PORT).contains_key("async") {
        assert!(
            Instant::now() < deadline,
            "Oak registered no async lane within 300 s of booting"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
    sling
}

/// Oak's answers once the lane has indexed every write and is paused,
/// then the store copied as `phase`; asserts the copy is at the paused
/// checkpoint.
fn answer_and_copy(
    sling: PodmanContainer,
    volume: &PodmanVolume,
    phase: &str,
    cases: &[QueryCase<'_>],
) -> (PathBuf, Vec<OakAnswer>) {
    wait_for_the_async_lane(PORT);
    let paused = lucene_reindex_lanes::pause_lanes(PORT);
    eprintln!("  {phase}: lanes paused at {paused:?}");
    let answers = oak_answers(PORT, cases);
    drop(sling);
    let store = query_store_from_volume(&volume.name, phase);
    let moved = lucene_reindex_lanes::lanes_moved_after_the_pause(&store, &paused);
    assert!(
        moved.is_empty(),
        "{phase}: the copied store is not the one Oak answered from: {moved:?}"
    );
    (store, answers)
}

/// Each case's difference from Oak on `store`, reported as it runs.
fn differences(
    phase: &str,
    store: &Path,
    cases: &[QueryCase<'_>],
    answers: &[OakAnswer],
) -> Vec<String> {
    assert_eq!(cases.len(), answers.len(), "one Oak answer per case");
    cases
        .iter()
        .zip(answers)
        .filter_map(|(case, oak)| {
            let froe = froe_query(store, None, &case.query);
            let verdict = compare_case(case, oak, &froe);
            eprintln!(
                "  {phase} {}: {}",
                case.name,
                if verdict.is_ok() { "same" } else { "DIFFERENT" }
            );
            verdict.err()
        })
        .collect()
}

/// Phase: `froe query` against Oak for QI §8.4.
#[test]
#[ignore = "requires podman and the pinned apache/sling image"]
pub(crate) fn query_scoring() {
    let volume = PodmanVolume::new(&format!("{CONTAINER}-volume"));
    bootstrap_volume(&format!("{CONTAINER}-bootstrap"), PORT, &volume.name);
    let feature = work_root().join(format!("{CONTAINER}.slingosgifeature"));
    write_feature(&feature, NO_PROPERTY_INDEX_CLEANER);

    // Store A: the first cycle.
    let sling = boot(&volume, &feature);
    qi_scoring(PORT);
    let mut owned_a = Cases::default();
    first_cycle_cases(&mut owned_a);
    let cases_a = owned_a.borrow();
    let (store_a, answers_a) = answer_and_copy(sling, &volume, PHASE, &cases_a);

    // Store B: the staged fixture and `scoringWide`.
    let sling = boot(&volume, &feature);
    build_wide_variant(PORT);
    wait_for_the_async_lane(PORT);
    assert_indexed(PORT, &["scoringWide"]);
    qi_scoring_second_segment(PORT);
    qi_scoring_delete(PORT);
    let mut owned_b = Cases::default();
    staged_cases(&mut owned_b);
    let cases_b = owned_b.borrow();
    let phase_b = format!("{PHASE}-staged");
    let (store_b, answers_b) = answer_and_copy(sling, &volume, &phase_b, &cases_b);

    drop(volume);
    let _ = std::fs::remove_file(&feature);

    let mut failures = differences(PHASE, &store_a, &cases_a, &answers_a);
    failures.extend(differences(&phase_b, &store_b, &cases_b, &answers_b));
    let total = cases_a.len() + cases_b.len();
    assert!(
        failures.is_empty(),
        "{PHASE}: {} of {total} cases differ from Oak\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    eprintln!("  {PHASE} phase passed: {total} cases");
}
