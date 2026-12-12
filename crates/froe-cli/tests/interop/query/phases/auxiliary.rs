//! The `auxiliary` query phase: QI §8.5 cases 1–18, excerpts, facets,
//! spellcheck, suggest, similar nodes, native queries and score
//! explanations, each compared through the shared comparison
//! ([`compare_cases`]) over QI §8.5's store ([`qi_auxiliary`]).
//!
//! Two cases need more than the query probe:
//!
//! * **#5 (OAK-318)** reads `Row.getValue("rep:excerpt(.)")`, a column the
//!   statement does not select. `froe query` prints only the selected
//!   columns, so Oak's side is the oracle probe's `rowvalue` section and
//!   froe's is [`froe::query::run`]'s [`RowValues`], the library call
//!   behind `froe query`; both are compared value by value.
//! * **#18 (hybrid)** adds a node to the `[async, nrt]` index's subtree,
//!   asks Oak before the async cycle (logged: the in-memory NRT state, which
//!   no store holds), then awaits the cycle, restarts Sling and asks again.
//!   froe, reading the store, is compared with that last answer (SCOPE).
//!
//! # What the image does with QI §8.5's statements
//!
//! Observed in the pinned image, and why some cases read differently from
//! the specification's sketch:
//!
//! * `includedPaths` does not confine planning: a statement on
//!   `[nt:unstructured]` under `/content/aux/facets` plans `auxSimilar`
//!   (rule `nt:unstructured`, five documents, `luceneQuery: *:*`), whose
//!   rows the path restriction then drops. The facet, statistical-facet,
//!   spellcheck and feature-vector cases therefore name their index with
//!   `OPTION(INDEX NAME …)`; each is also asked as the sketch wrote it.
//! * Spellcheck and suggest on `[nt:base]` traverse (the definitions' rules
//!   are `nt:unstructured`), and give no rows; on `[nt:unstructured]` the
//!   suggester answers. Oak re-checks each suggestion as a phrase on
//!   `:fulltext`, since `auxSpell`'s rule is full-text enabled (QI §6.4),
//!   so `auxSpell`'s `jcr:title` is `nodeScopeIndex`: without it every
//!   suggestion is dropped and S1 has no positive rows.
//! * `[rep:excerpt(jcr:title)]` throws `IllegalArgumentException: Invalid
//!   path: rep:excerpt(jcr:title)` while iterating: the column's name is
//!   mapped as a JCR path. E2 and E4 are asked that way, as QI §8.5 writes
//!   them, again over `auxSimilar`'s `text`, a name without a prefix, and
//!   over `auxEscape`'s `note`, whose value holds `/`, `&`, `<`, `>`, `"`
//!   and `'` around its `fox`, for E2's `&#x2F;`. The property excerpt
//!   (the Highlighter path) escapes them; the node excerpt (the postings
//!   path, E3) leaves every one as it is.

use std::panic::{AssertUnwindSafe, catch_unwind};

use froe::query::model::values::{PropertyValue, Value};
use froe::query::{QueryColumns, QueryRequest, QueryRow, RowSink, RowValues};

use super::*;
use crate::query::fixtures::{install_fixture_probes, qi_auxiliary, wait_for_the_async_lane};
use crate::query::oracle::{install_oracle_probe, oracle};

/// The phase's name, in reports and its work directory.
const PHASE: &str = "auxiliary";

/// The phase's Sling port and container.
const PORT: u16 = 8127;
const CONTAINER: &str = "froe-query-auxiliary";

/// QI §8.5 #5's statements, `rep:excerpt` selected, each with the columns
/// read by name from every row: over E2's `jcr:title`, and over `text`,
/// whose `red apples, red cherries` has the commas OAK-318 drops.
const OAK_318: [(&str, &str, &[&str]); 2] = [
    (
        "QI §8.5 #5",
        "SELECT [rep:excerpt] FROM [nt:unstructured] AS s \
         WHERE ISDESCENDANTNODE(s, '/content/aux/excerpt') AND CONTAINS(s.[jcr:title], 'fox')",
        &["rep:excerpt", "rep:excerpt(.)", "rep:excerpt(jcr:title)"],
    ),
    (
        "QI §8.5 #5 (text)",
        "SELECT [rep:excerpt] FROM [nt:unstructured] AS s \
         WHERE ISDESCENDANTNODE(s, '/content/aux/similar') AND CONTAINS(s.[text], 'red')",
        &[
            "rep:excerpt",
            "rep:excerpt(.)",
            "rep:excerpt(text)",
            "rep:excerpt(nothing)",
        ],
    ),
];

/// QI §8.5 #18's new node, added once the fixture is indexed and every
/// other case answered. Its title is a word no other case matches: froe
/// reads the store after it was added, Oak answered them before.
const HYBRID_NEW_NODE: &str = "/content/aux/hybrid/n3";

/// [`HYBRID_NEW_NODE`]'s title.
const HYBRID_NEW_TITLE: &str = "vixen";

/// QI §8.5 #18's statement.
const HYBRID_STATEMENT: &str = "SELECT [jcr:path] FROM [nt:unstructured] AS s \
    WHERE ISDESCENDANTNODE(s, '/content/aux/hybrid') AND s.[jcr:title] IN ('fox', 'vixen')";

/// The positive paths: per case, a column and text one of Oak's values in
/// it must hold, so a fixture that stops producing them fails the phase
/// rather than comparing two empty answers.
const POSITIVE: [(&str, &str, &str); 5] = [
    ("QI §8.5 #11 (appel)", "rep:spellcheck()", "apple"),
    ("QI §8.5 #11 (aply)", "rep:spellcheck()", "apply"),
    ("QI §8.5 #11 (apricoat)", "rep:spellcheck()", "apricot"),
    // The Highlighter path escapes every one.
    (
        "QI §8.5 #2 (note)",
        "rep:excerpt(note)",
        "a&#x2F;b &amp; the &lt;quick&gt; &quot;<strong>fox</strong>&quot; isn&#x27;t c&#x2F;d",
    ),
    // The postings path escapes nothing.
    (
        "QI §8.5 #3 (note)",
        "rep:excerpt",
        "[a/b & the <quick> \"<b>fox</b>\" isn't c/d]",
    ),
];

/// Asserts every [`POSITIVE`] case's Oak answer holds its text.
fn assert_positive(cases: &[QueryCase<'_>], answers: &[OakAnswer]) {
    for (name, column, text) in POSITIVE {
        let (_, answer) = cases
            .iter()
            .zip(answers)
            .find(|(case, _)| case.name == name)
            .unwrap_or_else(|| panic!("no case {name:?}"));
        let values = answer.column(column);
        eprintln!("  {PHASE} {name}: Oak's {column} {values:?}");
        assert!(
            values.iter().flatten().any(|value| value.contains(text)),
            "{PHASE} {name}: no {column} value holds {text:?}: {values:?}"
        );
    }
}

/// `SELECT [jcr:path], [rep:facet(tags)] FROM [nt:unstructured] AS s WHERE `.
macro_rules! facets {
    ($rest:literal) => {
        concat!(
            "SELECT [jcr:path], [rep:facet(tags)] FROM [nt:unstructured] AS s WHERE ",
            $rest
        )
    };
}

/// The statements of QI §8.5 #1–4 and #6–17, compared through the query
/// probe as they are.
#[allow(
    clippy::too_many_lines,
    reason = "one entry per specification case, read top to bottom"
)]
fn cases() -> Vec<QueryCase<'static>> {
    let sql2 = ProbeQuery::sql2;
    let case = QueryCase::new;
    vec![
        // E1: the fallback highlighter over the aggregated binary's text.
        case(
            "QI §8.5 #1",
            sql2(
                "SELECT [jcr:path], [rep:excerpt] FROM [nt:base] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/e1') AND CONTAINS(s.*, 'fox')",
            ),
        ),
        // E2: the property excerpt.
        case(
            "QI §8.5 #2",
            sql2(
                "SELECT [jcr:path], [rep:excerpt(jcr:title)] FROM [nt:unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/excerpt') \
                 AND CONTAINS(s.[jcr:title], 'fox')",
            ),
        ),
        case(
            "QI §8.5 #2 (text)",
            sql2(
                "SELECT [jcr:path], [rep:excerpt(text)] FROM [nt:unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/similar') AND CONTAINS(s.[text], 'red')",
            ),
        ),
        case(
            "QI §8.5 #2 (note)",
            sql2(
                "SELECT [jcr:path], [rep:excerpt(note)] FROM [oak:Unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/escape') AND CONTAINS(s.[note], 'fox')",
            ),
        ),
        // E3: the node excerpt through the postings highlighter.
        case(
            "QI §8.5 #3",
            sql2(
                "SELECT [jcr:path], [rep:excerpt] FROM [nt:unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/excerpt') \
                 AND CONTAINS(s.[jcr:title], 'fox')",
            ),
        ),
        case(
            "QI §8.5 #3 (note)",
            sql2(
                "SELECT [jcr:path], [rep:excerpt] FROM [oak:Unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/escape') AND CONTAINS(s.[note], 'fox')",
            ),
        ),
        // E4: both, the property column null (quirk N.2.2).
        case(
            "QI §8.5 #4",
            sql2(
                "SELECT [jcr:path], [rep:excerpt], [rep:excerpt(jcr:title)] \
                 FROM [nt:unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/excerpt') \
                 AND CONTAINS(s.[jcr:title], 'fox')",
            ),
        ),
        case(
            "QI §8.5 #4 (text)",
            sql2(
                "SELECT [jcr:path], [rep:excerpt], [rep:excerpt(text)] FROM [nt:unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/similar') AND CONTAINS(s.[text], 'red')",
            ),
        ),
        case(
            "QI §8.5 #4 (note)",
            sql2(
                "SELECT [jcr:path], [rep:excerpt], [rep:excerpt(note)] FROM [oak:Unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/escape') AND CONTAINS(s.[note], 'fox')",
            ),
        ),
        // F1: tied counts, label order and the 10-entry cut.
        case(
            "QI §8.5 #6",
            sql2(facets!(
                "ISDESCENDANTNODE(s, '/content/aux/facets') AND s.[a] >= 0 \
                 OPTION(INDEX NAME auxFacets)"
            )),
        ),
        case(
            "QI §8.5 #6 (unnamed)",
            sql2(facets!(
                "ISDESCENDANTNODE(s, '/content/aux/facets') AND s.[tags] IS NOT NULL"
            )),
        ),
        // F2: the index cannot evaluate the path restriction, so the counts
        // include `facets/out`.
        case(
            "QI §8.5 #7",
            sql2(facets!(
                "ISDESCENDANTNODE(s, '/content/aux/facets/in') AND s.[a] >= 0 \
                 OPTION(INDEX NAME auxFacets)"
            )),
        ),
        // F3: the label with `"` and U+0001, in f00's facets alone.
        case(
            "QI §8.5 #8",
            sql2(facets!(
                "ISDESCENDANTNODE(s, '/content/aux/facets') AND s.[tags] = $t \
                 OPTION(INDEX NAME auxFacets)"
            ))
            .bind("t", "String", "q\"uote\u{1}"),
        ),
        // F4: statistical mode, admin, `sampleSize = 5`, 50 hits.
        case(
            "QI §8.5 #9",
            sql2(facets!(
                "ISDESCENDANTNODE(s, '/content/aux/stat') \
                 AND s.[tags] IN ('s0', 's1', 's2', 's3') OPTION(INDEX NAME auxStat)"
            )),
        ),
        // F5: a union's facets, summed.
        case(
            "QI §8.5 #10",
            sql2(concat!(
                facets!("ISDESCENDANTNODE(s, '/content/aux/facets') AND s.[a] = 1"),
                " UNION ",
                facets!(
                    "ISDESCENDANTNODE(s, '/content/aux/facets') AND s.[b] = 2 \
                     OPTION(INDEX NAME auxFacets)"
                ),
            )),
        ),
        // S1: a misspelling, a word in the index, a 3-letter word.
        case(
            "QI §8.5 #11 (appel)",
            sql2(
                "SELECT [rep:spellcheck()] FROM [nt:unstructured] AS s \
                 WHERE SPELLCHECK('appel') OPTION(INDEX NAME auxSpell)",
            ),
        ),
        case(
            "QI §8.5 #11 (apple)",
            sql2(
                "SELECT [rep:spellcheck()] FROM [nt:unstructured] AS s \
                 WHERE SPELLCHECK('apple') OPTION(INDEX NAME auxSpell)",
            ),
        ),
        case(
            "QI §8.5 #11 (app)",
            sql2(
                "SELECT [rep:spellcheck()] FROM [nt:unstructured] AS s \
                 WHERE SPELLCHECK('app') OPTION(INDEX NAME auxSpell)",
            ),
        ),
        case(
            "QI §8.5 #11 (aply)",
            sql2(
                "SELECT [rep:spellcheck()] FROM [nt:unstructured] AS s \
                 WHERE SPELLCHECK('aply') OPTION(INDEX NAME auxSpell)",
            ),
        ),
        case(
            "QI §8.5 #11 (apricoat)",
            sql2(
                "SELECT [rep:spellcheck()] FROM [nt:unstructured] AS s \
                 WHERE SPELLCHECK('apricoat') OPTION(INDEX NAME auxSpell)",
            ),
        ),
        case(
            "QI §8.5 #11 (unnamed)",
            sql2(
                "SELECT [rep:spellcheck()] FROM [nt:unstructured] AS s WHERE SPELLCHECK('appel')",
            ),
        ),
        case(
            "QI §8.5 #11 (nt:base)",
            sql2(
                "SELECT [rep:spellcheck()] FROM [nt:base] AS s \
                 WHERE [jcr:path] = '/' AND SPELLCHECK('appel')",
            ),
        ),
        // S2: two characters (`textgrams`) and two words.
        case(
            "QI §8.5 #12 (qu)",
            sql2("SELECT [rep:suggest()] FROM [nt:unstructured] AS s WHERE SUGGEST('qu')"),
        ),
        case(
            "QI §8.5 #12 (quick bro)",
            sql2("SELECT [rep:suggest()] FROM [nt:unstructured] AS s WHERE SUGGEST('quick bro')"),
        ),
        case(
            "QI §8.5 #12 (nt:base)",
            sql2(
                "SELECT [rep:suggest()] FROM [nt:base] AS s \
                 WHERE [jcr:path] = '/' AND SUGGEST('qu')",
            ),
        ),
        // M1: MoreLikeThis over stored `full:` text.
        case(
            "QI §8.5 #13",
            sql2(
                "SELECT [jcr:path], [jcr:score] FROM [nt:base] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/similar') \
                 AND SIMILAR(., '/content/aux/similar/n1')",
            ),
        ),
        // M2: feature vectors, reranked.
        case(
            "QI §8.5 #14",
            sql2(
                "SELECT [jcr:path], [jcr:score] FROM [nt:unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/vectors') \
                 AND SIMILAR(., '/content/aux/vectors/n1') OPTION(INDEX NAME auxVectors)",
            ),
        ),
        case(
            "QI §8.5 #14 (unnamed)",
            sql2(
                "SELECT [jcr:path], [jcr:score] FROM [nt:base] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/vectors') \
                 AND SIMILAR(., '/content/aux/vectors/n1')",
            ),
        ),
        // N1: a native query and a malformed one.
        case(
            "QI §8.5 #15",
            sql2(
                r"SELECT [jcr:path] FROM [nt:base] AS s WHERE NATIVE('lucene', 'full\:jcr\:title:fox')",
            ),
        ),
        case(
            "QI §8.5 #15 (malformed)",
            sql2(
                r"SELECT [jcr:path] FROM [nt:base] AS s WHERE NATIVE('lucene', 'full\:jcr\:title:(fox')",
            ),
        ),
        // X1: `*:*` for similar, spellcheck and suggest; the parsed native
        // query; a malformed one fails the EXPLAIN.
        case(
            "QI §8.5 #16 (similar)",
            sql2(
                "EXPLAIN SELECT [jcr:path], [jcr:score] FROM [nt:base] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/similar') \
                 AND SIMILAR(., '/content/aux/similar/n1')",
            )
            .explain(),
        ),
        case(
            "QI §8.5 #16 (vectors)",
            sql2(
                "EXPLAIN SELECT [jcr:path], [jcr:score] FROM [nt:unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/vectors') \
                 AND SIMILAR(., '/content/aux/vectors/n1') OPTION(INDEX NAME auxVectors)",
            )
            .explain(),
        ),
        case(
            "QI §8.5 #16 (spellcheck)",
            sql2(
                "EXPLAIN SELECT [rep:spellcheck()] FROM [nt:unstructured] AS s \
                 WHERE SPELLCHECK('appel') OPTION(INDEX NAME auxSpell)",
            )
            .explain(),
        ),
        case(
            "QI §8.5 #16 (suggest)",
            sql2(
                "EXPLAIN SELECT [rep:suggest()] FROM [nt:unstructured] AS s WHERE SUGGEST('qu')",
            )
            .explain(),
        ),
        case(
            "QI §8.5 #16 (facets)",
            sql2(concat!(
                "EXPLAIN ",
                facets!(
                    "ISDESCENDANTNODE(s, '/content/aux/facets') AND s.[a] >= 0 \
                     OPTION(INDEX NAME auxFacets)"
                )
            ))
            .explain(),
        ),
        case(
            "QI §8.5 #16 (native)",
            sql2(
                r"EXPLAIN SELECT [jcr:path] FROM [nt:base] AS s WHERE NATIVE('lucene', 'full\:jcr\:title:fox')",
            )
            .explain(),
        ),
        case(
            "QI §8.5 #16 (malformed native)",
            sql2(
                r"EXPLAIN SELECT [jcr:path] FROM [nt:base] AS s WHERE NATIVE('lucene', 'full\:jcr\:title:(fox')",
            )
            .explain(),
        ),
        // X2: the score explanation of a two-term query.
        case(
            "QI §8.5 #17",
            sql2(
                "SELECT [jcr:path], [jcr:score], [oak:scoreExplanation] \
                 FROM [nt:unstructured] AS s \
                 WHERE ISDESCENDANTNODE(s, '/content/aux/excerpt') \
                 AND CONTAINS(s.[jcr:title], 'fox OR hound')",
            ),
        ),
    ]
}

/// One `Row.getValue(column)`: the value's `getString()` (`None` for a
/// null), or the `Throwable.toString()` of what it threw.
type ReadValue = Result<Option<String>, String>;

/// One row's read values: its path, then each column and what reading it
/// gave.
type ReadRow = (Option<String>, Vec<(String, ReadValue)>);

/// Every row's read values, or the exception the statement raised.
type ReadRows = Result<Vec<ReadRow>, String>;

/// One of QI §8.5 #5's statements through the oracle probe.
fn oak_row_values(port: u16, statement: &str, columns: &[&str]) -> ReadRows {
    let answer = oracle(
        port,
        "rowvalue",
        &[("statement", statement), ("columns", &columns.join("\n"))],
    );
    let mut rows: Vec<ReadRow> = Vec::new();
    for line in &answer {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["value", path, column, outcome @ ..] => {
                let path = unescape(path);
                let column = unescape(column).expect("a column name");
                let value = match outcome {
                    ["returned", text] => Ok(unescape(text)),
                    ["threw", class, message] => Err(thrown(class, message).to_string()),
                    _ => panic!("the oracle answered an unknown value line {line:?}"),
                };
                // A new row begins at the first column.
                if column == columns[0] {
                    rows.push((path, Vec::new()));
                }
                rows.last_mut()
                    .expect("a row begins with the first column")
                    .1
                    .push((column, value));
            }
            ["done"] => return Ok(rows),
            ["threw", class, message] => return Err(thrown(class, message).to_string()),
            _ => panic!("the oracle answered an unknown line {line:?}"),
        }
    }
    panic!("the oracle neither finished nor threw: {answer:?}")
}

/// `Value.getString()` of a value [`RowValues`] read.
fn value_text(value: &PropertyValue) -> String {
    value
        .values
        .iter()
        .map(|value| match value {
            Value::String(text) => text.printed().into_owned(),
            Value::Date(text) => text.clone(),
            Value::Long(number) => number.to_string(),
            Value::Boolean(truth) => truth.to_string(),
            other => panic!("QI §8.5 #5 reads only text, not {other:?}"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads `columns` of every row by name, as the oracle probe does.
struct RowValueSink<'a> {
    columns: &'a [&'a str],
    rows: Vec<ReadRow>,
}

impl RowSink for RowValueSink<'_> {
    fn columns(&mut self, _columns: &QueryColumns) -> std::io::Result<()> {
        Ok(())
    }

    fn row(&mut self, _row: &QueryRow) -> std::io::Result<()> {
        unreachable!("froe::query::run hands every row with its values")
    }

    fn row_with_values(&mut self, row: &QueryRow, values: &dyn RowValues) -> std::io::Result<()> {
        let read = self
            .columns
            .iter()
            .map(|&column| {
                let value = values
                    .value(column)
                    .map(|value| value.as_ref().map(value_text))
                    .map_err(|error| error.to_string());
                (column.to_owned(), value)
            })
            .collect();
        self.rows.push((row.path.clone(), read));
        Ok(())
    }
}

/// One of QI §8.5 #5's statements through `froe::query::run` on `store`,
/// on a thread with the engine's stack, as `froe query` runs it.
fn froe_row_values(store: &Path, statement: &'static str, columns: &'static [&str]) -> ReadRows {
    let store = store.to_owned();
    std::thread::Builder::new()
        .name("froe-query-oak-318".to_owned())
        .stack_size(froe::query::STACK_SIZE)
        .spawn(move || {
            let repository = froe::Repository::open(&store).expect("open the store");
            let head = repository.head();
            let request = QueryRequest {
                statement: statement.to_owned(),
                language: froe::query::Language::Sql2,
                no_literals: false,
                limit: None,
                offset: None,
                bindings: Vec::new(),
                data_store: None,
            };
            let mut sink = RowValueSink {
                columns,
                rows: Vec::new(),
            };
            froe::query::run(&repository, &head, &request, &mut sink)
                .map(|_| sink.rows)
                .map_err(|error| error.to_string())
        })
        .expect("spawn the query thread")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Compares QI §8.5 #5: every row's path and every value read, in order;
/// the reports of the statements that differ.
fn compare_row_values(oak: &[ReadRows], store: &Path) -> Vec<String> {
    OAK_318
        .iter()
        .zip(oak)
        .filter_map(|(&(name, statement, columns), oak)| {
            let froe = froe_row_values(store, statement, columns);
            let same = *oak == froe;
            eprintln!(
                "  {PHASE} {name}: {}",
                if same { "same" } else { "DIFFERENT" }
            );
            (!same).then(|| {
                format!(
                    "{name}: Row.getValue of {columns:?} differs\n\
                     statement: {statement:?}\n--- Oak ---\n{oak:#?}\n--- froe ---\n{froe:#?}"
                )
            })
        })
        .collect()
}

/// Starts the phase's Sling on `volume` and waits for it.
fn start_sling(volume: &PodmanVolume, feature: &Path) -> PodmanContainer {
    let sling = PodmanContainer::run_detached_with_feature(CONTAINER, PORT, &volume.name, feature);
    wait_for_sling(PORT, CONTAINER);
    sling
}

/// Logs how much Oak answered, so a case that compares nothing shows.
fn log_answer(case: &QueryCase<'_>, answer: &OakAnswer) {
    eprintln!(
        "  {PHASE} {}: Oak answered {} rows{}",
        case.name,
        answer.rows.len(),
        answer
            .failure
            .as_ref()
            .map_or_else(String::new, |failure| format!(", then {}", failure.thrown))
    );
}

/// QI §8.5 #1–18 against Oak in the pinned image, every case compared and
/// none skipped.
#[test]
#[ignore = "requires podman and the pinned apache/sling image"]
pub(crate) fn auxiliary_features_match_oak() {
    let volume = PodmanVolume::new(&format!("{CONTAINER}-volume"));
    bootstrap_volume(&format!("{CONTAINER}-bootstrap"), PORT, &volume.name);
    let feature = work_root().join(format!("{CONTAINER}.slingosgifeature"));
    write_feature(&feature, NO_PROPERTY_INDEX_CLEANER);
    let sling = start_sling(&volume, &feature);
    install_fixture_probes(PORT);
    install_oracle_probe(PORT);
    let fixture = qi_auxiliary(PORT);
    eprintln!("  {PHASE}: {} holds {} nodes", fixture.name, fixture.nodes);

    let mut cases = cases();
    let mut answers = oak_answers(PORT, &cases);
    let oak_318: Vec<ReadRows> = OAK_318
        .iter()
        .map(|&(name, statement, columns)| {
            let rows = oak_row_values(PORT, statement, columns);
            eprintln!("  {PHASE} {name}: Oak answered {rows:?}");
            rows
        })
        .collect();

    // QI §8.5 #18: new content, Oak before the cycle, then after the cycle
    // and a restart.
    let hybrid = QueryCase::new("QI §8.5 #18", ProbeQuery::sql2(HYBRID_STATEMENT));
    sling_post_fields(
        PORT,
        HYBRID_NEW_NODE,
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("jcr:title", HYBRID_NEW_TITLE),
        ],
    );
    let before = oak_query(PORT, &hybrid.query);
    eprintln!("  {PHASE} QI §8.5 #18 before the async cycle: {before:?}");
    wait_for_the_async_lane(PORT);
    drop(sling);
    let sling = start_sling(&volume, &feature);
    answers.push(oak_query(PORT, &hybrid.query));
    cases.push(hybrid);
    drop(sling);
    for (case, answer) in cases.iter().zip(&answers) {
        log_answer(case, answer);
    }
    let positive = catch_unwind(AssertUnwindSafe(|| assert_positive(&cases, &answers)));

    let store = query_store_from_volume(&volume.name, PHASE);
    let row_values = compare_row_values(&oak_318, &store);
    let rest = catch_unwind(AssertUnwindSafe(|| {
        compare_cases(PHASE, &store, None, &cases, &answers);
    }));
    drop(volume);
    let _ = std::fs::remove_file(&feature);
    assert!(
        row_values.is_empty(),
        "{PHASE}: {}",
        row_values.join("\n\n")
    );
    for outcome in [positive, rest] {
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }
}
