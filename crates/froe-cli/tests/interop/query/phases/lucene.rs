//! The `lucene` query phase: QI §8.2 cases 1–18 and §8.3 cases 1–16,
//! Lucene planning, query construction and full-text parsing, each compared
//! through the shared comparison ([`super::compare_case`]).
//!
//! Every case is a statement's rows (`jcr:path` and `jcr:score`, plus the
//! columns the case is about) and, as a second case named `… explain`, its
//! `EXPLAIN` row, so the `lucene:` plan line (`luceneQuery:`,
//! `fulltextCondition:`, `estimatedEntries:`) is compared byte for byte.
//!
//! # Two stores
//!
//! - **Store A** holds 1316's QI §8.2 and §8.3 fixtures and the variants
//!   below, and answers every case but #4 of §8.2. Sling is restarted after
//!   the last write: QI §8.2 #16 asks for it (a hybrid definition's NRT
//!   documents are gone after a restart, which is the view froe reads), and
//!   a freshly started JVM is what froe models anyway (thread-race policy).
//! - **Store B** adds a compatVersion 1 definition (§8.2 #4) to store A on a
//!   second boot. `LuceneIndex` plans every full-text query when such a
//!   definition exists, so it would take store A's §8.3 cases from `ftTest`.
//!
//! Before Oak answers, the async lane has indexed every write and is
//! paused, and the copied store must still name the paused checkpoint
//! ([`lucene_reindex_lanes::lanes_moved_after_the_pause`]): Oak and froe
//! read the same index.
//!
//! # Variants built here
//!
//! The QI §8.2 and §8.3 variants 1316 left to the phases. Each one is kept
//! out of every other case's plan: a primary type of its own (`lt:…`, not
//! a subtype of `nt:unstructured`, so `qtest` and `ftTest` index none of
//! its nodes and plan none of its queries), or `queryPaths` (gate 7 of QI
//! §3.2), or `selectionPolicy = tag`.
//!
//! | Case | Definition | Isolation |
//! | --- | --- | --- |
//! | §8.2 #3 | `qidle`: a lane no scheduler runs, so it never gets `:data` | its type `lt:idle` |
//! | §8.2 #4 | `qv1`: `compatVersion = 1` | store B |
//! | §8.2 #18 | `qtag` (`tags = [x]`), `qpolicy` (`tags = [y]`, `selectionPolicy = tag`) | `queryPaths = [/content/q/g0]`; the policy |
//! | §8.3 #12 (a) | `ftNoScope`: `text` analyzed, no node-scope property | its type `lt:ns` |
//! | §8.3 #14 | `ftAnalyzer`: `analyzers/default` a `Standard` tokenizer, no filter | its type `lt:an` |
//! | §8.3 #15 | `ftAgg` (aggregate `jcr:content`), `ftNoAgg` (none), on `nt:base` | `queryPaths`, `includedPaths` |
//!
//! Where the plain statement would be planned by another of the store's
//! definitions, the case names its index with `option(index name …)`
//! (QI §3.2 gate 1), which keeps the case's definition and its plan text.

use super::*;

use fixtures::{
    FULLTEXT_DOCUMENTS, install_fixture_probes, qi_fulltext, qi_lucene_node_type,
    qi_lucene_planning, qi_lucene_relative, qi_lucene_sync, wait_for_the_async_lane,
};

/// The phase's name, as every report names it.
const PHASE: &str = "lucene";

/// The phase's Sling port, used by no other phase.
const PORT: u16 = 8130;

/// The phase's container; one at a time, booted three times.
const CONTAINER: &str = "froe-query-lucene";

// --- Building through the edit probe ---

/// Edit-probe lines one JCR save applies.
#[derive(Default)]
struct Lines(Vec<String>);

impl Lines {
    /// `path` as a `primary_type` node with `properties`: `name=value` a
    /// `STRING`, `name=Type:value` or `name=Type[]:v1|v2` typed, a bare
    /// `name` a `Boolean` `true`.
    fn node(&mut self, path: &str, primary_type: &str, properties: &[&str]) -> &mut Self {
        self.0.push(probe_line("add-node", &[path, primary_type]));
        for property in properties {
            self.set(path, property);
        }
        self
    }

    fn set(&mut self, path: &str, property: &str) {
        let (name, value) = property
            .split_once('=')
            .unwrap_or((property, "Boolean:true"));
        let (code, multiple, text) = match value.split_once(':') {
            Some(("Long", text)) => ("3", false, text),
            Some(("Double", text)) => ("4", false, text),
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

    /// A Lucene definition at `/oak:index/<name>` with `attributes`, and
    /// its index rules, each `(node type, [(key, attributes)])`.
    fn lucene(&mut self, name: &str, attributes: &[&str], rules: &[Rule<'_>]) {
        let root = format!("/oak:index/{name}");
        let mut definition = vec!["type=lucene"];
        definition.extend(attributes);
        self.node(&root, "oak:QueryIndexDefinition", &definition);
        if rules.is_empty() {
            return;
        }
        self.node(&format!("{root}/indexRules"), "nt:unstructured", &[]);
        for (node_type, properties) in rules {
            let rule = format!("{root}/indexRules/{node_type}");
            self.node(&rule, "nt:unstructured", &[]);
            self.node(&format!("{rule}/properties"), "nt:unstructured", &[]);
            for (key, attributes) in *properties {
                let name = format!("name={key}");
                let mut attributes = attributes.to_vec();
                if !attributes.iter().any(|item| item.starts_with("name=")) {
                    attributes.insert(0, &name);
                }
                self.node(
                    &format!("{rule}/properties/{key}"),
                    "nt:unstructured",
                    &attributes,
                );
            }
        }
    }

    /// Saves the lines in one JCR session; Oak must accept them.
    fn apply(&self, port: u16) {
        if let Some(refusal) = oak_run(port, &self.0.join("\n")).refusal {
            panic!("Oak refused the lucene phase's batch: {refusal}");
        }
    }
}

/// A property definition: its key and attributes (`Lines::node` items).
type Property<'a> = (&'a str, &'a [&'a str]);

/// An index rule: its node type and property definitions.
type Rule<'a> = (&'a str, &'a [Property<'a>]);

/// The phase's node types: none a subtype of `nt:unstructured`.
const TYPES: &str = "<lt = 'https://froe.invalid/ns/lucene-phase'>\n\
                     [lt:idle] > oak:Unstructured\n\
                     [lt:ns] > oak:Unstructured\n\
                     [lt:an] > oak:Unstructured\n";

/// QI §8.2 #16's node written after `qsync` is indexed, so its sync
/// `:property-index` holds it.
fn add_a_synchronously_indexed_node(port: u16) {
    let mut lines = Lines::default();
    lines.node("/content/qsync/s3", "nt:unstructured", &["status=a"]);
    lines.apply(port);
}

/// The store A variants (module documentation), in one save.
fn build_variants(port: u16) {
    let mut lines = Lines::default();
    lines.0.push(probe_line("register-cnd", &[TYPES, "1"]));
    planning_variants(&mut lines);
    full_text_variants(&mut lines);
    aggregate_variants(&mut lines);
    lines.apply(port);
}

/// QI §8.2 #3 and #18.
fn planning_variants(lines: &mut Lines) {
    // QI §8.2 #3.
    lines.lucene(
        "qidle",
        &["compatVersion=Long:2", "async=String[]:froe-idle"],
        &[("lt:idle", &[("idlep", &["propertyIndex"])])],
    );
    lines
        .node("/content/qidle", "nt:unstructured", &[])
        .node("/content/qidle/i1", "lt:idle", &["idlep=x"])
        .node("/content/qidle/i2", "lt:idle", &["idlep=y"]);

    // QI §8.2 #18.
    let status: &[Property<'_>] = &[("status", &["propertyIndex"])];
    lines.lucene(
        "qtag",
        &[
            "compatVersion=Long:2",
            "async=async",
            "evaluatePathRestrictions",
            "tags=String[]:x",
            "queryPaths=String[]:/content/q/g0",
        ],
        &[("nt:unstructured", status)],
    );
    lines.lucene(
        "qpolicy",
        &[
            "compatVersion=Long:2",
            "async=async",
            "evaluatePathRestrictions",
            "tags=String[]:y",
            "selectionPolicy=tag",
        ],
        &[("nt:unstructured", status)],
    );
}

/// QI §8.3 #12 (a) and #14.
fn full_text_variants(lines: &mut Lines) {
    // QI §8.3 #12 (a).
    lines.lucene(
        "ftNoScope",
        &[
            "compatVersion=Long:2",
            "async=String[]:async",
            "includedPaths=String[]:/content/ftns",
        ],
        &[("lt:ns", &[("text", &["analyzed"])])],
    );
    lines
        .node("/content/ftns", "nt:unstructured", &[])
        .node("/content/ftns/d1", "lt:ns", &["text=hello world"])
        .node("/content/ftns/d2", "lt:ns", &["text=other words"]);

    // QI §8.3 #14.
    lines.lucene(
        "ftAnalyzer",
        &[
            "compatVersion=Long:2",
            "async=String[]:async",
            "includedPaths=String[]:/content/ftan",
        ],
        &[("lt:an", &[("text", &["analyzed", "nodeScopeIndex"])])],
    );
    lines
        .node("/oak:index/ftAnalyzer/analyzers", "nt:unstructured", &[])
        .node(
            "/oak:index/ftAnalyzer/analyzers/default",
            "nt:unstructured",
            &[],
        )
        .node(
            "/oak:index/ftAnalyzer/analyzers/default/tokenizer",
            "nt:unstructured",
            &["name=Standard"],
        );
    lines
        .node("/content/ftan", "nt:unstructured", &[])
        .node("/content/ftan/d1", "lt:an", &["text=ANDROID phone"])
        .node("/content/ftan/d2", "lt:an", &["text=andROID tablet"])
        .node("/content/ftan/d3", "lt:an", &["text=android watch"]);
}

/// QI §8.3 #15: `ftAgg` and `ftNoAgg`, each over its own subtree.
fn aggregate_variants(lines: &mut Lines) {
    let text: &[Property<'_>] = &[("text", &["analyzed", "nodeScopeIndex"])];
    for (name, root, aggregate) in [
        ("ftAgg", "/content/ftag1", true),
        ("ftNoAgg", "/content/ftag2", false),
    ] {
        let included = format!("includedPaths=String[]:{root}");
        let query = format!("queryPaths=String[]:{root}");
        lines.lucene(
            name,
            &[
                "compatVersion=Long:2",
                "async=String[]:async",
                &included,
                &query,
            ],
            &[("nt:base", text)],
        );
        if aggregate {
            let aggregates = format!("/oak:index/{name}/aggregates");
            lines
                .node(&aggregates, "nt:unstructured", &[])
                .node(&format!("{aggregates}/nt:base"), "nt:unstructured", &[])
                .node(
                    &format!("{aggregates}/nt:base/include0"),
                    "nt:unstructured",
                    &["path=jcr:content"],
                );
        }
        lines
            .node(root, "nt:unstructured", &[])
            .node(&format!("{root}/f1"), "nt:unstructured", &[])
            .node(
                &format!("{root}/f1/jcr:content"),
                "nt:unstructured",
                &["text=x marks the spot"],
            )
            .node(&format!("{root}/f2"), "nt:unstructured", &["text=x alone"])
            .node(
                &format!("{root}/f2/jcr:content"),
                "nt:unstructured",
                &["text=nothing here"],
            );
    }
}

/// Store B's compatVersion 1 definition (QI §8.2 #4) and its content.
fn build_version_one(port: u16) {
    let mut lines = Lines::default();
    lines.lucene(
        "qv1",
        &[
            "compatVersion=Long:1",
            "async=async",
            "fulltextEnabled",
            "includedPaths=String[]:/content/qv1",
        ],
        &[],
    );
    lines
        .node("/content/qv1", "nt:unstructured", &[])
        .node("/content/qv1/z1", "nt:unstructured", &["text=zebra hello"])
        .node("/content/qv1/z2", "nt:unstructured", &["text=zebra"])
        .node(
            "/content/qv1/z3",
            "oak:Unstructured",
            &["text=zebra crossing"],
        );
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

/// One case before borrowing: its name, statement and language.
struct OwnedCase {
    name: String,
    statement: String,
    language: Language,
}

/// A list of cases under construction.
#[derive(Default)]
struct Cases(Vec<OwnedCase>);

impl Cases {
    /// The rows of `statement`, a JCR-SQL2 statement, and its `EXPLAIN`.
    fn sql2(&mut self, name: &str, statement: &str) -> &mut Self {
        self.both(name, statement, Language::Sql2)
    }

    /// The rows of `statement`, an `XPath` statement, and its `explain`.
    fn xpath(&mut self, name: &str, statement: &str) -> &mut Self {
        self.both(name, statement, Language::XPath)
    }

    fn both(&mut self, name: &str, statement: &str, language: Language) -> &mut Self {
        self.0.push(OwnedCase {
            name: name.to_owned(),
            statement: statement.to_owned(),
            language,
        });
        let keyword = if language == Language::XPath {
            "explain"
        } else {
            "EXPLAIN"
        };
        self.0.push(OwnedCase {
            name: format!("{name} explain"),
            statement: format!("{keyword} {statement}"),
            language,
        });
        self
    }

    fn borrow(&self) -> Vec<QueryCase<'_>> {
        self.0
            .iter()
            .map(|case| {
                QueryCase::new(
                    &case.name,
                    ProbeQuery::sql2(&case.statement).in_language(case.language),
                )
            })
            .collect()
    }
}

/// `SELECT [jcr:path], [jcr:score]` and `columns` over `[node_type]`.
fn select(columns: &str, node_type: &str, rest: &str) -> String {
    format!("SELECT [jcr:path], [jcr:score]{columns} FROM [{node_type}] AS s {rest}")
}

/// `OPTION(INDEX NAME qtest)`: in store A the narrower `qrel` (an
/// `nt:base` rule over four documents) and `ftTest` (nine documents, any
/// restriction it cannot evaluate planned as `*:*`) undercut `qtest` on
/// most of these statements (observed in the pinned image), so each case
/// names the definition whose plan it is about; #1 also runs unnamed.
const QTEST: &str = " OPTION(INDEX NAME qtest)";

/// `SELECT [jcr:path], [jcr:score]` over `nt:unstructured`, planned by
/// `qtest`.
fn on_qtest(rest: &str) -> String {
    select("", "nt:unstructured", &format!("{rest}{QTEST}"))
}

/// [`on_qtest`] with the column `column` too.
fn on_qtest_with(column: &str, rest: &str) -> String {
    select(
        &format!(", s.[{column}]"),
        "nt:unstructured",
        &format!("{rest}{QTEST}"),
    )
}

/// QI §8.2 #1–#7, answered by store A.
fn planning_cases(cases: &mut Cases) {
    let q = on_qtest;
    cases.sql2("QI §8.2 #1", &q("WHERE s.[status] = 'a'")).sql2(
        "QI §8.2 #1 unnamed",
        &select("", "nt:unstructured", "WHERE s.[status] = 'a'"),
    );
    cases
        .sql2(
            "QI §8.2 #2 descendant",
            &q("WHERE s.[status] = 'a' AND ISDESCENDANTNODE(s, '/content/q')"),
        )
        .sql2(
            "QI §8.2 #2 child",
            &q("WHERE s.[status] = 'a' AND ISCHILDNODE(s, '/content/q')"),
        )
        .sql2(
            "QI §8.2 #2 same",
            &q("WHERE s.[status] = 'a' AND ISSAMENODE(s, '/content/q/n1')"),
        );
    cases.sql2(
        "QI §8.2 #3",
        &select("", "lt:idle", "WHERE s.[idlep] = 'x'"),
    );
    cases.sql2("QI §8.2 #5", &select("", "my:type", ""));
    cases.sql2("QI §8.2 #6", &q("WHERE ISCHILDNODE(s, '/content/q')"));
    cases.sql2(
        "QI §8.2 #7 exact",
        &q("WHERE ISSAMENODE(s, '/content/q/n1')"),
    );
    cases
        .sql2(
            "QI §8.2 #7 parent",
            &format!(
                "SELECT c.[jcr:path], p.[jcr:path] FROM [nt:unstructured] AS c \
                 INNER JOIN [nt:unstructured] AS p ON ISCHILDNODE(c, p) \
                 WHERE ISSAMENODE(c, '/content/q/g0/h/n9'){QTEST}"
            ),
        )
        .sql2(
            "QI §8.2 #7 parent of the root",
            &format!(
                "SELECT c.[jcr:path], p.[jcr:path] FROM [nt:base] AS c \
                 INNER JOIN [nt:unstructured] AS p ON ISCHILDNODE(c, p) \
                 WHERE ISSAMENODE(c, '/'){QTEST}"
            ),
        );
}

/// QI §8.2 #8–#18, answered by store A.
fn property_cases(cases: &mut Cases) {
    let q = on_qtest;
    let typed = on_qtest_with;
    cases.sql2(
        "QI §8.2 #8",
        &q("WHERE s.[price] = 2.5 AND s.[status] = 'a' AND s.[count] > 3"),
    );
    cases
        .sql2(
            "QI §8.2 #9 prefix",
            &typed("status", "WHERE s.[status] LIKE 'ab%'"),
        )
        .sql2(
            "QI §8.2 #9 escaped",
            &typed("status", "WHERE s.[status] LIKE 'a\\%b%'"),
        );
    cases.sql2(
        "QI §8.2 #10",
        &typed("price", "WHERE s.[price] IS NOT NULL"),
    );
    cases.sql2("QI §8.2 #11", &typed("status", "WHERE s.[status] <> 'a'"));
    cases
        .sql2("QI §8.2 #12 marker", &q("WHERE s.[marker] IS NULL"))
        .sql2(
            "QI §8.2 #12 status",
            &q("WHERE s.[status] IS NULL AND ISDESCENDANTNODE(s, '/content/q')"),
        );
    cases
        .sql2("QI §8.2 #13 count", &typed("count", "ORDER BY s.[count]"))
        .sql2(
            "QI §8.2 #13 count desc",
            &typed("count", "ORDER BY s.[count] DESC"),
        )
        .sql2(
            "QI §8.2 #13 status",
            &typed("status", "ORDER BY s.[status]"),
        );
    cases.sql2(
        "QI §8.2 #14",
        &q("WHERE CONTAINS(s.*, 'shared') ORDER BY s.[jcr:score] DESC"),
    );
    cases.sql2(
        "QI §8.2 #15",
        &select("", "nt:base", "WHERE s.[jcr:content/status] = 'a'"),
    );
    cases.sql2(
        "QI §8.2 #16",
        &select(
            "",
            "nt:unstructured",
            "WHERE s.[status] = 'a' OPTION(INDEX NAME qsync)",
        ),
    );
    cases.sql2("QI §8.2 #17", &q("WHERE s.[count] LIKE '1%'"));
    let g0 = |option: &str| {
        select(
            "",
            "nt:unstructured",
            &format!("WHERE s.[status] = 'a' AND ISDESCENDANTNODE(s, '/content/q/g0'){option}"),
        )
    };
    cases
        .sql2("QI §8.2 #18 no option", &g0(""))
        .sql2("QI §8.2 #18 name", &g0(QTEST))
        .sql2("QI §8.2 #18 tag", &g0(" OPTION(INDEX TAG x)"))
        .sql2("QI §8.2 #18 policy tag", &g0(" OPTION(INDEX TAG y)"))
        .sql2(
            "QI §8.2 #18 policy name",
            &g0(" OPTION(INDEX NAME qpolicy)"),
        )
        .sql2("QI §8.2 #18 unknown tag", &g0(" OPTION(INDEX TAG z)"));
}

/// QI §8.3 on `ftTest` (and its own definitions for #12 (a), #14, #15).
fn full_text_cases(cases: &mut Cases) {
    let contains = |name: &str, text: &str| {
        (
            format!("QI §8.3 #{name}"),
            select(
                "",
                "nt:unstructured",
                &format!("WHERE CONTAINS(s.*, '{text}')"),
            ),
        )
    };
    for (name, text) in [
        ("1", "hello world"),
        ("2", "\"hello world\""),
        ("3", "hello OR world"),
        ("4", "a b OR c"),
        ("5", "a AND b"),
        ("6 minus", "-hello"),
        ("6 minus and", "-hello world"),
        ("7 leading wildcard", "*oo"),
        ("7 single wildcard", "f?o"),
        ("7 fuzzy", "foo~"),
        ("8 colon", "a:b"),
        ("8 hyphen", "foo-bar"),
        ("8 slash", "x/y"),
        ("8 equals", "x=y"),
        ("9", "foo^2 bar"),
        ("10", "\"a b\"~2"),
        ("11", "a OR"),
        ("12 (b) term", "hello"),
        ("12 (b) no token", "..."),
        ("13 range", "[a TO c]"),
        ("13 less than", "x<5"),
        ("16 any", "?{\"inferenceModelConfig\":\"m\"}?hello"),
    ] {
        let (name, statement) = contains(name, text);
        cases.sql2(&name, &statement);
    }
    let q = |rest: &str| select("", "nt:unstructured", rest);
    cases
        .sql2("QI §8.3 #6 not", &q("WHERE NOT CONTAINS(s.*, 'hello')"))
        .sql2("QI §8.3 #6 not or", &q("WHERE NOT CONTAINS(s.*, 'a OR b')"))
        .sql2("QI §8.3 #7 prefix", &q("WHERE CONTAINS(s.[title], 'Foo*')"))
        .sql2(
            "QI §8.3 #16 property",
            &q("WHERE CONTAINS(s.[text], '?{\"inferenceModelConfig\":\"m\"}?hello')"),
        );
    cases
        .sql2(
            "QI §8.3 #12 (a) term",
            &select("", "lt:ns", "WHERE CONTAINS(s.*, 'hello')"),
        )
        .sql2(
            "QI §8.3 #12 (a) no token",
            &select("", "lt:ns", "WHERE CONTAINS(s.*, '...')"),
        )
        // Unnamed, Sling's own `/oak:index/lucene` plans `lt:ns`
        // (observed): `ftNoScope` by name, and on its property.
        .sql2(
            "QI §8.3 #12 (a) named",
            &select(
                "",
                "lt:ns",
                "WHERE CONTAINS(s.*, 'hello') OPTION(INDEX NAME ftNoScope)",
            ),
        )
        .sql2(
            "QI §8.3 #12 (a) property",
            &select("", "lt:ns", "WHERE CONTAINS(s.[text], 'hello')"),
        );
    cases
        .sql2(
            "QI §8.3 #14 upper",
            &select("", "lt:an", "WHERE CONTAINS(s.*, 'ANDROID')"),
        )
        .sql2(
            "QI §8.3 #14 other",
            &select("", "lt:an", "WHERE CONTAINS(s.*, 'phone')"),
        );
    cases
        .xpath(
            "QI §8.3 #15 aggregate",
            "/jcr:root/content/ftag1//*[jcr:contains(jcr:content, 'marks')]",
        )
        .xpath(
            "QI §8.3 #15 no aggregate",
            "/jcr:root/content/ftag2//*[jcr:contains(jcr:content, 'marks')]",
        );
}

/// QI §8.2 #4, answered by store B.
fn version_cases(cases: &mut Cases) {
    cases
        .sql2(
            "QI §8.2 #4 version 1",
            &select("", "nt:base", "WHERE CONTAINS(s.*, 'zebra')"),
        )
        .sql2(
            "QI §8.2 #4 version 1 or",
            &select(
                "",
                "nt:base",
                "WHERE CONTAINS(s.*, 'zebra') OR CONTAINS(s.*, 'crossing')",
            ),
        )
        .sql2(
            "QI §8.2 #4 both",
            &select("", "nt:unstructured", "WHERE CONTAINS(s.*, 'hello')"),
        )
        .sql2(
            "QI §8.2 #4 version 2",
            &select(
                "",
                "nt:unstructured",
                "WHERE CONTAINS(s.*, 'hello') OPTION(INDEX NAME ftTest)",
            ),
        );
}

// --- Running ---

/// Boots the phase's Sling on `volume` with the cleaner switched off.
fn boot(volume: &PodmanVolume, feature: &Path) -> PodmanContainer {
    let sling = PodmanContainer::run_detached_with_feature(CONTAINER, PORT, &volume.name, feature);
    wait_for_sling(PORT, CONTAINER);
    sling
}

/// Boots again on a volume whose probes are installed, once Oak has
/// registered its lanes: Sling answers before their `MBean` exists.
fn reboot(volume: &PodmanVolume, feature: &Path) -> PodmanContainer {
    let sling = boot(volume, feature);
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

/// Phase: `froe query` against Oak for QI §8.2 and §8.3.
#[test]
#[ignore = "requires podman and the pinned apache/sling image"]
pub(crate) fn query_lucene() {
    let volume = PodmanVolume::new(&format!("{CONTAINER}-volume"));
    bootstrap_volume(&format!("{CONTAINER}-bootstrap"), PORT, &volume.name);
    let feature = work_root().join(format!("{CONTAINER}.slingosgifeature"));
    write_feature(&feature, NO_PROPERTY_INDEX_CLEANER);

    // Store A.
    let sling = boot(&volume, &feature);
    install_fixture_probes(PORT);
    qi_lucene_planning(PORT);
    qi_lucene_node_type(PORT);
    qi_lucene_relative(PORT);
    qi_lucene_sync(PORT);
    add_a_synchronously_indexed_node(PORT);
    qi_fulltext(PORT, &FULLTEXT_DOCUMENTS);
    build_variants(PORT);
    wait_for_the_async_lane(PORT);
    assert_indexed(
        PORT,
        &[
            "qtag",
            "qpolicy",
            "ftNoScope",
            "ftAnalyzer",
            "ftAgg",
            "ftNoAgg",
        ],
    );
    drop(sling);
    let mut owned_a = Cases::default();
    planning_cases(&mut owned_a);
    property_cases(&mut owned_a);
    full_text_cases(&mut owned_a);
    let cases_a = owned_a.borrow();
    let sling = reboot(&volume, &feature);
    let (store_a, answers_a) = answer_and_copy(sling, &volume, PHASE, &cases_a);
    let mut failures = differences(PHASE, &store_a, &cases_a, &answers_a);

    // Store B.
    let sling = reboot(&volume, &feature);
    build_version_one(PORT);
    wait_for_the_async_lane(PORT);
    assert_indexed(PORT, &["qv1"]);
    drop(sling);
    let mut owned_b = Cases::default();
    version_cases(&mut owned_b);
    let cases_b = owned_b.borrow();
    let sling = reboot(&volume, &feature);
    let phase_b = format!("{PHASE}-version-one");
    let (store_b, answers_b) = answer_and_copy(sling, &volume, &phase_b, &cases_b);

    drop(volume);
    let _ = std::fs::remove_file(&feature);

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
