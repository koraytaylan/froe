//! The cases that settle the query specifications' open questions, run
//! through Oak alone in the pinned image: the query probe for statements,
//! and an oracle probe (`ORACLE_PROBE`) for the facts only Oak's own
//! objects reach — the JVM's properties, `PropertyState.getValue(LONG)`,
//! Jackrabbit's `XMLChar`, Lucene's query-syntax escaper, `Row.getValue` of
//! a column the statement did not select, and a property removed below an
//! index past every editor.
//!
//! Every assertion is Oak's observed answer; the specification each one
//! settles records it with the case:
//!
//! | Check | Settles | Recorded in |
//! | --- | --- | --- |
//! | [`image_facts`] | the JVM's locale, zone, stack and heap; `booleanClauseLimit`; commons-collections | QE §1.4, QI §7 |
//! | [`union_ties`] | `mergeSorted` ties | QL §12.4, §17 #2 |
//! | [`measure_counts`] | `MEASURE` counts | QL §12.5, §17 #5 |
//! | [`excerpts`] | `SimpleExcerptProvider` | QL §12.8, §17 #1 |
//! | [`exception_texts`] | the JDK's texts, `IllegalArgumentException` wrapping | QL §1.3, §16, §17 #4 |
//! | [`lucene_sort_missing_values`] | Lucene sort of missing and multi-valued values | QE §7.3, §16 #2 |
//! | [`mixed_joins`] | outer and inner joins mixed | QE §8.4, §16 #3 |
//! | [`compare_equal_values`] | `compareTo`-equal values under `DISTINCT` | QE §7.4, §16 #4 |
//! | [`property_conversions`], [`unique_key_without_entry`] | the texts of `getValue(LONG)` and unique keys | QI §7 |
//! | [`xml_chars`], [`escape_texts`] | `XMLChar`; `StringIndexOutOfBoundsException` | QI §7, §4.5.2 |
//! | [`nesting_bounds`] | `R-query-stack-depth` stays below the overflow | QL §13.5 |
//!
//! The content lives under [`ROOT`] and two definitions of its own, beside
//! QE F5 ([`qe_f5`]); none of it belongs to a phase.

use std::fmt::Write as _;

use super::fixtures::{install_fixture_probes, qe_f5, wait_for_the_async_lane};
use super::*;

/// The oracle probe's source (see the module documentation).
const ORACLE_PROBE: &str = include_str!("../probe/oracle_probe.jsp");

/// The oracle probe's script folder.
const ORACLE_SCRIPT_FOLDER: &str = "/apps/froe/oakoracle";

/// The resource the oracle probe is requested through.
const ORACLE_RESOURCE: &str = "/content/froe-oak-oracle";

/// The oracle's own content.
const ROOT: &str = "/content/o";

/// Uploads the oracle probe and creates the resource that runs it.
pub(crate) fn install_oracle_probe(port: u16) {
    sling_post_fields(
        port,
        ORACLE_SCRIPT_FOLDER,
        &[("jcr:primaryType", "sling:Folder")],
    );
    let file = std::env::temp_dir().join(format!(
        "froe-oak-oracle-probe-{}-POST.jsp",
        std::process::id()
    ));
    std::fs::write(&file, ORACLE_PROBE).expect("write the oracle probe");
    let output = Command::new("curl")
        .args(["-s", "-m", "120", "-u", "admin:admin"])
        .args(["-w", "\nHTTP %{http_code}", "-F"])
        .arg(format!("POST.jsp=@{}", file.display()))
        .arg(format!("http://localhost:{port}{ORACLE_SCRIPT_FOLDER}"))
        .output()
        .expect("upload the oracle probe");
    let _ = std::fs::remove_file(&file);
    let response = String::from_utf8_lossy(&output.stdout);
    assert!(
        response.contains("\nHTTP 2"),
        "installing the oracle probe failed:\n{response}"
    );
    sling_post_fields(
        port,
        ORACLE_RESOURCE,
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("sling:resourceType", "froe/oakoracle"),
        ],
    );
}

/// Runs one section of the oracle probe; its answer lines, as printed.
pub(crate) fn oracle(port: u16, section: &str, parameters: &[(&str, &str)]) -> Vec<String> {
    let mut command = Command::new("curl");
    command.args(["-s", "-m", "900", "-u", "admin:admin"]);
    command.args(["-w", "\nHTTP %{http_code}"]);
    command.args(["--data-urlencode", "_charset_=UTF-8"]);
    command.args(["--data-urlencode", &format!("section={section}")]);
    for (name, value) in parameters {
        command
            .arg("--data-urlencode")
            .arg(format!("{name}={value}"));
    }
    command.arg(format!("http://localhost:{port}{ORACLE_RESOURCE}.html"));
    let output = command.output().expect("run the oracle probe");
    let response = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, status) = response
        .rsplit_once("\nHTTP ")
        .unwrap_or_else(|| panic!("the oracle probe did not answer:\n{response}"));
    assert!(
        status.trim() == "200",
        "the oracle probe broke (HTTP {}) on {section}:\n{}",
        status.trim(),
        &body[..body.len().min(4000)]
    );
    body.lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// Asserts that every line of `expected` is among `answer`'s.
fn assert_lines(answer: &[String], expected: &[&str], what: &str) {
    for line in expected {
        assert!(
            answer.iter().any(|answered| answered == line),
            "{what}: Oak did not answer {line:?}; it answered:\n{}",
            answer.join("\n")
        );
    }
}

/// A Sling post of `fields` on `path`, an `nt:unstructured` node.
fn node(port: u16, path: &str, fields: &[(&str, &str)]) {
    let mut all = vec![("jcr:primaryType", "nt:unstructured")];
    all.extend_from_slice(fields);
    sling_post_fields(port, path, &all);
}

/// The oracle's content: the union sides, the compare-equal values, the
/// sorted documents and their definition, the excerpt node, and a unique
/// index whose key `v1` later loses its `entry`.
fn content(port: u16) {
    node(port, ROOT, &[]);
    for path in ["u", "u/l", "u/r", "s", "x", "c"] {
        node(port, &format!("{ROOT}/{path}"), &[]);
    }
    let long = [("k@TypeHint", "Long")];
    for index in 1..=3 {
        for side in ["l/a", "r/b"] {
            let mut fields = vec![("k", "1")];
            fields.extend_from_slice(&long);
            node(port, &format!("{ROOT}/u/{side}{index}"), &fields);
        }
    }
    node(port, &format!("{ROOT}/u/l/a4"), &[("k", "0"), long[0]]);
    node(port, &format!("{ROOT}/u/r/b4"), &[("k", "2"), long[0]]);
    node(
        port,
        &format!("{ROOT}/z"),
        &[
            ("d", "2020-01-01T00:00:00.000Z"),
            ("d@TypeHint", "Date"),
            ("e", "2020-01-01T01:00:00.000+01:00"),
            ("e@TypeHint", "Date"),
            ("x", "1.0"),
            ("x@TypeHint", "Decimal"),
            ("y", "1.00"),
            ("y@TypeHint", "Decimal"),
        ],
    );
    let sorted: [(&str, &[(&str, &str)]); 6] = [
        ("m1", &[("s", "b"), ("n", "5"), ("f", "2.5")]),
        ("m2", &[]),
        ("m3", &[("n", "-3"), ("f", "-1.5")]),
        ("m4", &[("s", "a"), ("n", "0"), ("f", "0")]),
        (
            "m5",
            &[
                ("s", "c"),
                ("s", "a"),
                ("n", "7"),
                ("n", "-9"),
                ("f", "9"),
                ("f", "-9"),
            ],
        ),
        ("m6", &[]),
    ];
    for (name, values) in sorted {
        let multiple = values.iter().filter(|(key, _)| *key == "n").count() > 1;
        let mut fields = vec![("tag", "t")];
        fields.extend_from_slice(values);
        if values.iter().any(|(key, _)| *key == "n") {
            fields.push(("n@TypeHint", if multiple { "Long[]" } else { "Long" }));
            fields.push(("f@TypeHint", if multiple { "Double[]" } else { "Double" }));
        }
        if multiple {
            fields.push(("s@TypeHint", "String[]"));
        }
        node(port, &format!("{ROOT}/s/{name}"), &fields);
    }
    node(
        port,
        &format!("{ROOT}/x/e1"),
        &[
            ("text", "alpha"),
            ("kind", "x"),
            ("html", "x <b>Alpha</b> & 'alphas' \"q\" alpha-beta ALPHA"),
            ("html2", "second alpha"),
        ],
    );
    node(port, &format!("{ROOT}/c/a"), &[("oracleUnique", "v1")]);
    node(port, &format!("{ROOT}/c/b"), &[("oracleUnique", "v2")]);
    definitions(port);
}

/// The oracle's two definitions: `oracleSort` over the sorted documents and
/// the unique `oracleUnique`.
fn definitions(port: u16) {
    let flag = |name: &'static str| (name, "true");
    let rule = "indexRules/nt:unstructured/properties";
    let mut definition: Vec<(String, String)> = [
        ("jcr:primaryType", "oak:QueryIndexDefinition"),
        ("type", "lucene"),
        ("compatVersion", "2"),
        ("compatVersion@TypeHint", "Long"),
        ("async", "async"),
        flag("evaluatePathRestrictions"),
        ("evaluatePathRestrictions@TypeHint", "Boolean"),
        ("includedPaths", "/content/o/s"),
        ("includedPaths@TypeHint", "String[]"),
        ("indexRules/jcr:primaryType", "nt:unstructured"),
        (
            "indexRules/nt:unstructured/jcr:primaryType",
            "nt:unstructured",
        ),
    ]
    .iter()
    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
    .collect();
    definition.push((
        format!("{rule}/jcr:primaryType"),
        "nt:unstructured".to_owned(),
    ));
    for (property, ordered) in [
        ("tag", None),
        ("s", Some("String")),
        ("n", Some("Long")),
        ("f", Some("Double")),
    ] {
        let mut set = |name: &str, value: &str| {
            definition.push((format!("{rule}/{property}/{name}"), value.to_owned()));
        };
        set("name", property);
        set("propertyIndex", "true");
        set("propertyIndex@TypeHint", "Boolean");
        if let Some(kind) = ordered {
            set("ordered", "true");
            set("ordered@TypeHint", "Boolean");
            set("type", kind);
        }
    }
    let fields: Vec<(&str, &str)> = definition
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    sling_post_fields(port, "/oak:index/oracleSort", &fields);
    sling_post_fields(
        port,
        "/oak:index/oracleUnique",
        &[
            ("jcr:primaryType", "oak:QueryIndexDefinition"),
            ("type", "property"),
            ("propertyNames", "oracleUnique"),
            ("propertyNames@TypeHint", "Name[]"),
            ("unique", "true"),
            ("unique@TypeHint", "Boolean"),
            ("reindex", "true"),
            ("reindex@TypeHint", "Boolean"),
        ],
    );
}

/// The paths a statement returns (paths mode).
fn paths(port: u16, statement: &str) -> Vec<String> {
    let answer = oak_query(port, &ProbeQuery::sql2(statement).paths()).expect_success(statement);
    answer
        .paths
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|path| path.unwrap_or_else(|| "null".to_owned()))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

/// Each row's values as `type:text`, `null` for a null, space-separated.
fn rows(port: u16, statement: &str) -> Vec<String> {
    let answer = oak_query(port, &ProbeQuery::sql2(statement)).expect_success(statement);
    answer
        .rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|cell| {
                    cell.map_or_else(
                        || "null".to_owned(),
                        |cell| format!("{}:{}", cell.property_type, cell.text),
                    )
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

/// The exception a statement raises, as the JCR caller sees it.
fn failure(port: u16, query: &ProbeQuery<'_>) -> String {
    let answer = oak_query(port, query);
    let failure = answer.failure.clone().unwrap_or_else(|| {
        panic!(
            "Oak answered {:?} without an exception: {answer:?}",
            query.statement
        )
    });
    failure.thrown.to_string()
}

/// QE §1.4 and QI §7: the JVM, Lucene's clause limit and the
/// commons-collections bundle.
fn image_facts(port: u16) {
    let answer = oracle(port, "facts", &[]);
    assert_lines(
        &answer,
        &[
            "property\tuser.language\ten",
            "property\tuser.country\tUS",
            "property\tuser.timezone\tEtc/UTC",
            "property\tfile.encoding\tUTF-8",
            "property\tjava.runtime.version\t21.0.10+7-LTS",
            "locale\ten-US",
            "timezone\tEtc/UTC",
            "vmoption\tThreadStackSize\t1024\tDEFAULT",
            "vmoption\tShowCodeDetailsInExceptionMessages\ttrue\tDEFAULT",
            "booleanClauseLimit\t1024",
            "bundle\torg.apache.commons.commons-collections4\t4.5.0",
            "wired\tArrayListValuedHashMap\torg.apache.commons.commons-collections4\t4.5.0",
            "log\t2.0\t0x1.62e42fefa39efp-1",
            "log\t1.1\t0x1.8663f793c46ccp-4",
            "pow1.1\t10\t0x1.4bffc0c03023ep1",
            "pow1.1\t200\t0x1.6a372f8ebc20ep27",
        ],
        "the image's facts",
    );
    // No `-X`/`-D` argument sizes the stack or heap or sets an `oak.*`
    // property: the heap is the JVM's ergonomic quarter of the machine.
    for line in &answer {
        if let Some(argument) = line.strip_prefix("argument\t") {
            assert!(
                !(argument.starts_with("-Xss")
                    || argument.starts_with("-Xmx")
                    || argument.starts_with("-Doak.")
                    || argument.starts_with("-XX:ThreadStackSize")),
                "a JVM argument QE §1.4 does not expect: {argument}"
            );
        }
    }
    assert!(
        answer.iter().any(
            |line| line.starts_with("vmoption\tMaxHeapSize\t") && line.ends_with("\tERGONOMIC")
        ),
        "{answer:?}"
    );
    // The limit at work: 1024 clauses answer, 1025 throw `TooManyClauses`,
    // which the cursor swallows (no rows, no exception).
    let terms = |count: usize| {
        (1..count).fold(String::new(), |mut out, index| {
            let _ = write!(out, "w{index} OR ");
            out
        }) + "alpha"
    };
    let statement = |count: usize| {
        format!(
            "SELECT [jcr:path] FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, '/content/qe/l') \
             AND CONTAINS(s.text, '{}')",
            terms(count)
        )
    };
    assert_eq!(paths(port, &statement(1024)).len(), 5);
    assert_eq!(paths(port, &statement(1025)), Vec::<String>::new());
}

/// QL §12.4: on equal sort keys `mergeSorted` takes the side that did not
/// give the previous row; at the start, the left.
fn union_ties(port: u16) {
    let side = |parent: &str, extra: &str| {
        format!(
            "SELECT [jcr:path], [k] FROM [nt:unstructured] AS s WHERE ISCHILDNODE(s, '{ROOT}/u/{parent}'){extra}"
        )
    };
    let union = |extra: &str, order: &str| {
        format!(
            "{} UNION {} ORDER BY [k]{order}",
            side("l", extra),
            side("r", extra)
        )
    };
    let short = |rows: Vec<String>| -> Vec<String> {
        rows.iter()
            .map(|row| {
                row.split(' ')
                    .next()
                    .unwrap_or_default()
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(
        short(rows(port, &union(" AND [k] = 1", ""))),
        ["a2", "b2", "a3", "b3", "a1", "b1"]
    );
    assert_eq!(
        short(rows(port, &union("", ""))),
        ["a4", "b2", "a2", "b3", "a3", "b1", "a1", "b4"]
    );
    assert_eq!(
        short(rows(port, &union("", " DESC"))),
        ["b4", "a2", "b2", "a3", "b3", "a1", "b1", "a4"]
    );
}

/// QL §12.5: `query` counts the rows returned, each selector the rows its
/// cursor delivered; the column names stay the measured statement's.
fn measure_counts(port: u16) {
    let measure = |condition: &str| {
        let statement =
            format!("MEASURE SELECT [jcr:path] FROM [nt:unstructured] AS s WHERE {condition}");
        let answer = oak_query(port, &ProbeQuery::sql2(&statement)).expect_success(&statement);
        assert_eq!(answer.columns, ["jcr:path"], "{answer:?}");
        answer
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.as_ref().map_or("null", |cell| cell.text.as_str()))
                    .collect::<Vec<_>>()
                    .join("=")
            })
            .collect::<Vec<_>>()
    };
    let parent = format!("ISCHILDNODE(s, '{ROOT}/u/l')");
    assert_eq!(measure(&parent), ["query=4", "s=4"]);
    assert_eq!(
        measure(&format!("{parent} AND [k] = 1")),
        ["query=3", "s=4"]
    );
    assert_eq!(
        measure("ISDESCENDANTNODE(s, '/content/qe/l') AND CONTAINS(s.*, 'alpha')"),
        ["query=5", "s=5"]
    );
}

/// QL §12.8: `Row.getValue` of an excerpt column the statement did not
/// select (`SimpleExcerptProvider`), and of one it did.
fn excerpts(port: u16) {
    let statement = format!(
        "SELECT [jcr:path] FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, '{ROOT}/x') AND CONTAINS(s.*, 'alpha')"
    );
    let columns =
        "rep:excerpt\nrep:excerpt(.)\nrep:excerpt(text)\nrep:excerpt(HTML)\nrep:excerpt(nothing)";
    let answer = oracle(
        port,
        "rowvalue",
        &[("statement", &statement), ("columns", columns)],
    );
    let e1 = format!("{ROOT}/x/e1");
    let html = "x &lt;b&gt;<strong>Alpha</strong>&lt;/b&gt; &amp; &apos;alphas&apos; &quot;q&quot; <strong>alpha</strong>-beta <strong>ALPHA</strong>";
    assert_eq!(
        answer,
        [
            format!(
                "value\t{e1}\trep:excerpt\tthrew\tjava.lang.StringIndexOutOfBoundsException\tRange [0, -1) out of bounds for length 11"
            ),
            format!(
                "value\t{e1}\trep:excerpt(.)\treturned\t<div><span>{html} x <strong>alpha</strong> second <strong>alpha</strong></span></div>"
            ),
            format!(
                "value\t{e1}\trep:excerpt(text)\treturned\t<div><span><strong>alpha</strong></span></div>"
            ),
            format!("value\t{e1}\trep:excerpt(HTML)\treturned\t<div><span>{html}</span></div>"),
            format!("value\t{e1}\trep:excerpt(nothing)\treturned\t{e1}"),
            "done".to_owned(),
        ]
    );
    // Selected, the Lucene index answers `rep:excerpt` with an empty string
    // and `rep:excerpt(text)` with null when `text` is not `useInExcerpt`.
    let selected = format!(
        "SELECT [rep:excerpt], [rep:excerpt(text)] FROM [nt:unstructured] AS s \
         WHERE ISDESCENDANTNODE(s, '{ROOT}/x') AND CONTAINS(s.*, 'alpha')"
    );
    assert_eq!(rows(port, &selected), ["String: null"]);
}

/// QL §1.3 and §16: the texts the JDK and Oak give the JCR caller.
fn exception_texts(port: u16) {
    let invalid = "javax.jcr.query.InvalidQueryException: ";
    let cast = |kind: &str| {
        failure(
            port,
            &ProbeQuery::sql2(&format!(
                "SELECT [jcr:path] FROM [nt:unstructured] AS s WHERE ISCHILDNODE(s, '{ROOT}') AND [k] = CAST('x' AS {kind})"
            )),
        )
    };
    let input = "java.lang.NumberFormatException: For input string: \"x\"";
    assert_eq!(cast("LONG"), format!("{invalid}{input}"));
    assert_eq!(cast("DOUBLE"), format!("{invalid}{input}"));
    assert_eq!(
        cast("DECIMAL"),
        format!(
            "{invalid}java.lang.NumberFormatException: Character x is neither a decimal digit number, \
             decimal point, nor \"e\" notation exponential mark."
        )
    );
    assert_eq!(
        cast("DATE"),
        format!("{invalid}java.lang.IllegalArgumentException: Not a date string: x")
    );
    let traversal = format!(
        "{invalid}java.lang.IllegalArgumentException: No enum constant \
         org.apache.jackrabbit.oak.query.QueryOptions.Traversal.FOO"
    );
    assert_eq!(
        failure(
            port,
            &ProbeQuery::sql2("SELECT [jcr:path] FROM [nt:base] OPTION(TRAVERSAL foo)")
        ),
        traversal
    );
    let xpath = format!("/jcr:root{ROOT}//*[@k = 1] option(traversal foo)");
    assert_eq!(
        failure(port, &ProbeQuery::sql2(&xpath).in_language(Language::XPath)),
        traversal
    );
    let answer = oracle(port, "substring", &[]);
    assert_eq!(
        answer,
        [
            "substring\t0\t4\tthrew\tjava.lang.StringIndexOutOfBoundsException\tRange [0, 4) out of bounds for length 3",
            "substring\t4\t5\tthrew\tjava.lang.StringIndexOutOfBoundsException\tRange [4, 5) out of bounds for length 3",
            "substring\t2\t1\tthrew\tjava.lang.StringIndexOutOfBoundsException\tRange [2, 1) out of bounds for length 3",
            "substring\t4\t-1\tthrew\tjava.lang.StringIndexOutOfBoundsException\tRange [4, 3) out of bounds for length 3",
            "substring\t-1\t-1\tthrew\tjava.lang.StringIndexOutOfBoundsException\tRange [-1, 3) out of bounds for length 3",
        ]
    );
}

/// QE §7.3: an index-sorted `STRING` puts documents without the doc value
/// first ascending and last descending, `LONG`/`DOUBLE` read them as 0, ties
/// go by doc id ascending both ways, a multi-valued property has no doc
/// value, and the rows carry no score.
fn lucene_sort_missing_values(port: u16) {
    let base = format!(
        "SELECT [jcr:path], [jcr:score] FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '{ROOT}/s') AND [tag] = 't'"
    );
    let names = |order: &str| -> Vec<String> {
        rows(port, &format!("{base}{order}"))
            .iter()
            .map(|row| {
                let (path, score) = row.split_once(' ').expect("two columns");
                if !order.is_empty() {
                    assert_eq!(score, "Double:NaN", "{row}");
                }
                path.rsplit('/').next().unwrap_or_default().to_owned()
            })
            .collect()
    };
    assert_eq!(names(""), ["m4", "m1", "m2", "m5", "m6", "m3"]);
    assert_eq!(names(" ORDER BY [s]"), ["m2", "m5", "m6", "m3", "m4", "m1"]);
    assert_eq!(
        names(" ORDER BY [s] DESC"),
        ["m1", "m4", "m2", "m5", "m6", "m3"]
    );
    for numeric in ["n", "f"] {
        assert_eq!(
            names(&format!(" ORDER BY [{numeric}]")),
            ["m3", "m4", "m2", "m5", "m6", "m1"]
        );
        assert_eq!(
            names(&format!(" ORDER BY [{numeric}] DESC")),
            ["m1", "m4", "m2", "m5", "m6", "m3"]
        );
    }
    let explain = format!("EXPLAIN {base} ORDER BY [s]");
    let answer = oak_query(port, &ProbeQuery::sql2(&explain).explain()).expect_success(&explain);
    let plan = answer.rows[0][0].as_ref().expect("a plan").text.clone();
    assert!(
        plan.contains(
            "sortOrder: [{ propertyName : s, propertyType : UNDEFINED, order : ASCENDING }]"
        ),
        "{plan}"
    );
}

/// QE §8.4: a left outer join followed by an inner join loses the outer
/// side; an inner join followed by a left outer join fails to prepare.
fn mixed_joins(port: u16) {
    let outer_then_inner = format!(
        "SELECT [a].[jcr:path], [b].[jcr:path], [c].[jcr:path] FROM [nt:unstructured] AS a \
         LEFT OUTER JOIN [nt:unstructured] AS b ON ISCHILDNODE(b, a) \
         INNER JOIN [nt:unstructured] AS c ON ISSAMENODE(c, a) WHERE ISDESCENDANTNODE(a, '{ROOT}/u')"
    );
    let answer = oak_query(port, &ProbeQuery::sql2(&outer_then_inner).paths())
        .expect_success(&outer_then_inner);
    assert_eq!(answer.selectors, ["c", "b", "a"]);
    let expected: Vec<Vec<Option<String>>> = [
        "l", "l/a2", "l/a3", "l/a4", "l/a1", "r", "r/b4", "r/b2", "r/b3", "r/b1",
    ]
    .iter()
    .map(|path| {
        let path = Some(format!("{ROOT}/u/{path}"));
        vec![path.clone(), None, path]
    })
    .collect();
    assert_eq!(answer.paths, expected);
    let explain = format!("EXPLAIN {outer_then_inner}");
    let plan = oak_query(port, &ProbeQuery::sql2(&explain).explain())
        .expect_success(&explain)
        .rows[0][0]
        .as_ref()
        .expect("a plan")
        .text
        .clone();
    assert!(plan.starts_with("[nt:unstructured] as [a] /* "), "{plan}");
    assert!(
        plan.contains(" */ inner join [nt:unstructured] as [c] /* "),
        "{plan}"
    );
    assert!(
        plan.ends_with(" */ on issamenode([c], [a], [.])") && !plan.contains("as [b]"),
        "{plan}"
    );
    let inner_then_outer = format!(
        "SELECT [a].[jcr:path], [b].[jcr:path], [c].[jcr:path] FROM [nt:unstructured] AS a \
         INNER JOIN [nt:unstructured] AS b ON ISCHILDNODE(b, a) \
         LEFT OUTER JOIN [nt:unstructured] AS c ON ISCHILDNODE(c, b) WHERE ISDESCENDANTNODE(a, '{ROOT}/u')"
    );
    let npe = "java.lang.NullPointerException: Cannot invoke \
               \"org.apache.jackrabbit.oak.query.ast.SourceImpl.prepare(org.apache.jackrabbit.oak.query.plan.ExecutionPlan)\" \
               because \"best\" is null";
    for query in [
        ProbeQuery::sql2(&inner_then_outer),
        ProbeQuery::sql2(&format!("EXPLAIN {inner_then_outer}")).explain(),
    ] {
        let answer = oak_query(port, &query);
        let failure = answer.failure.as_ref().expect("Oak fails to prepare");
        assert_eq!(
            (failure.stage, failure.thrown.to_string()),
            (Stage::Execute, npe.to_owned())
        );
    }
}

/// QE §7.4: values equal by `compareTo` with different strings are both
/// kept by a union's distinct; equal strings collapse.
fn compare_equal_values(port: u16) {
    let union = |left: &str, right: &str| {
        let side = |column: &str| {
            format!("SELECT [{column}] FROM [nt:unstructured] AS s WHERE ISSAMENODE(s, '{ROOT}/z')")
        };
        rows(port, &format!("{} UNION {}", side(left), side(right)))
    };
    assert_eq!(
        union("d", "e"),
        [
            "Date:2020-01-01T00:00:00.000Z",
            "Date:2020-01-01T01:00:00.000+01:00"
        ]
    );
    assert_eq!(union("x", "y"), ["Decimal:1.0", "Decimal:1.00"]);
    assert_eq!(union("d", "d"), ["Date:2020-01-01T00:00:00.000Z"]);
}

/// QI §7 (§2.3.3): `getValue(Type.LONG)` of segment-backed properties.
fn property_conversions(port: u16) {
    let mut answer = oracle(port, "getlong", &[]);
    answer.sort();
    let npe = "Cannot invoke \"java.util.Calendar.getTimeInMillis()\" because the return value of \
               \"org.apache.jackrabbit.oak.plugins.value.Conversions$5.toCalendar()\" is null";
    assert_eq!(
        answer,
        [
            "getlong\tboolean\tthrew\tjava.lang.NumberFormatException\tFor input string: \"true\""
                .to_owned(),
            format!("getlong\tdate\tthrew\tjava.lang.NullPointerException\t{npe}"),
            "getlong\tdecimal\treturned\t12".to_owned(),
            "getlong\tdouble\treturned\t0".to_owned(),
            "getlong\tempty\tthrew\tjava.lang.NumberFormatException\tFor input string: \"\""
                .to_owned(),
            "getlong\temptymulti\tthrew\tjava.lang.IllegalStateException\t\\N".to_owned(),
            "getlong\tmulti\tthrew\tjava.lang.IllegalStateException\t\\N".to_owned(),
            "getlong\tname\tthrew\tjava.lang.NumberFormatException\tFor input string: \"a:b\""
                .to_owned(),
            "getlong\tstring\tthrew\tjava.lang.NumberFormatException\tFor input string: \"x\""
                .to_owned(),
        ]
    );
}

/// QI §7 (§2.4): a unique key without `entry` — `count` (one value) and
/// `produce` (several) throw helpful `NullPointerException`s.
fn unique_key_without_entry(port: u16) {
    let removed = oracle(
        port,
        "remove",
        &[
            ("path", "/oak:index/oracleUnique/:index/v1"),
            ("name", "entry"),
        ],
    );
    assert_eq!(removed, ["removed\ttrue"]);
    let select = |condition: &str| {
        format!("SELECT [jcr:path] FROM [nt:base] WHERE [oracleUnique] {condition}")
    };
    let npe = "java.lang.NullPointerException: Cannot invoke \"org.apache.jackrabbit.oak.api.PropertyState.count()\" because ";
    assert_eq!(
        failure(port, &ProbeQuery::sql2(&select("= 'v1'"))),
        format!(
            "{npe}the return value of \"org.apache.jackrabbit.oak.spi.state.NodeState.getProperty(String)\" is null"
        )
    );
    for list in ["IN ('v1', 'v2')", "IN ('v2', 'v1')"] {
        assert_eq!(
            failure(port, &ProbeQuery::sql2(&select(list))),
            format!("{npe}\"s\" is null")
        );
    }
}

/// QI §7: Jackrabbit's `XMLChar` agrees with the JDK table froe reads,
/// unit by unit over the BMP.
fn xml_chars(port: u16) {
    let mut image = vec![u8::MAX; 0x1_0000];
    for line in oracle(port, "xmlchar", &[]) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [_, start, end, flags] = fields[..] else {
            panic!("an unexpected line {line:?}");
        };
        let parse = |hex: &str| usize::from_str_radix(hex, 16).expect("hex");
        image[parse(start)..=parse(end)].fill(flags.parse().expect("flags"));
    }
    let table = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../froe/src/index/lucene/analysis/custom/data/jdk/xml-chars.txt"),
    )
    .expect("froe's XMLChar table");
    let runs: Vec<(usize, u8)> = table
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            (fields.next() == Some("xml10")).then(|| {
                let start =
                    usize::from_str_radix(fields.next().expect("a start"), 16).expect("hex");
                (
                    start,
                    u8::from_str_radix(fields.next().expect("flags"), 16).expect("hex"),
                )
            })
        })
        .collect();
    for (index, &(start, value)) in runs.iter().enumerate() {
        let end = runs.get(index + 1).map_or(0x1_0000, |&(next, _)| next);
        let froe = u8::from(value & 0x04 != 0) | (u8::from(value & 0x08 != 0) << 1);
        for (unit, &got) in image.iter().enumerate().take(end).skip(start) {
            assert_eq!(got, froe, "XMLChar of U+{unit:04X}");
        }
    }
}

/// QI §4.5.2: Lucene's escaper cuts a lengthened lower-case copy, and the
/// JDK names the range.
fn escape_texts(port: u16) {
    let inputs = [
        "a\u{130}\u{130}\"b",
        "\u{130}\u{130}\u{130}:x",
        "\u{130} \u{130}*",
    ]
    .map(|text| base64(text.as_bytes()))
    .join("\n");
    let answer = oracle(port, "escape", &[("inputs", &inputs)]);
    let range = "threw\tjava.lang.StringIndexOutOfBoundsException\tRange";
    assert_eq!(
        answer,
        [
            format!(
                "escape\ta\\u0130\\u0130\"b\tSTRING\t{range} [5, 6) out of bounds for length 5"
            ),
            format!(
                "escape\ta\\u0130\\u0130\"b\tNORMAL\t{range} [5, 6) out of bounds for length 5"
            ),
            "escape\t\\u0130\\u0130\\u0130:x\tSTRING\treturned\t\\u0130\\u0130\\u0130:x".to_owned(),
            format!(
                "escape\t\\u0130\\u0130\\u0130:x\tNORMAL\t{range} [0, 6) out of bounds for length 5"
            ),
            "escape\t\\u0130 \\u0130*\tSTRING\treturned\t\\u0130 \\u0130*".to_owned(),
            "escape\t\\u0130 \\u0130*\tNORMAL\treturned\t\\u0130 \\\\\\u0130*".to_owned(),
        ]
    );
}

/// One recursion shape: its language and the statement at depth `depth`.
struct Shape {
    name: &'static str,
    language: Language,
    build: fn(usize) -> String,
}

/// The parser-recursion shapes QL §13.5 measures, each built at a depth.
const SHAPES: [Shape; 6] = [
    Shape {
        name: "SQL-2 parentheses",
        language: Language::Sql2,
        build: |depth| {
            format!(
                "SELECT * FROM [nt:unstructured] AS s WHERE ISCHILDNODE(s, '/froe-none') AND {}s.[x] = 1{}",
                "(".repeat(depth),
                ")".repeat(depth)
            )
        },
    },
    Shape {
        name: "SQL-2 functions",
        language: Language::Sql2,
        build: |depth| {
            format!(
                "SELECT * FROM [nt:unstructured] AS s WHERE ISCHILDNODE(s, '/froe-none') AND {}NAME(s){} = 'a'",
                "LOWER(".repeat(depth),
                ")".repeat(depth)
            )
        },
    },
    Shape {
        name: "XPath parentheses",
        language: Language::XPath,
        build: |depth| {
            format!(
                "/jcr:root/froe-none/*[{}@x = 1{}]",
                "(".repeat(depth),
                ")".repeat(depth)
            )
        },
    },
    Shape {
        name: "XPath functions",
        language: Language::XPath,
        build: |depth| {
            format!(
                "/jcr:root/froe-none/*[{}@x{} = 'a']",
                "fn:lower-case(".repeat(depth),
                ")".repeat(depth)
            )
        },
    },
    Shape {
        name: "full-text parentheses",
        language: Language::Sql2,
        build: |depth| {
            format!(
                "SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, '/content') AND CONTAINS(s.*, '{}alpha{}')",
                "(".repeat(depth),
                ")".repeat(depth)
            )
        },
    },
    Shape {
        name: "Lucene native parentheses",
        language: Language::Sql2,
        build: |depth| {
            format!(
                "SELECT * FROM [nt:base] AS s WHERE NATIVE(s, 'lucene', '{}alpha{}')",
                "(".repeat(depth),
                ")".repeat(depth)
            )
        },
    },
];

/// froe's `Settings::nesting_depth_limit` (`R-query-stack-depth`).
const NESTING_DEPTH_LIMIT: usize = 500;

/// froe's `XPath` `TREE_DEPTH_LIMIT` (`R-query-stack-depth`).
const TREE_DEPTH_LIMIT: usize = 250;

/// The `XPath` shapes Oak recurses over without parser recursion: chains,
/// `|` lists and nested path unions, each at a length.
const TREE_SHAPES: [Shape; 4] = [
    Shape {
        name: "XPath and chain",
        language: Language::XPath,
        build: |length| {
            let terms: Vec<String> = (0..length).map(|_| "@x = 1".to_owned()).collect();
            format!("/jcr:root/froe-none/*[{}]", terms.join(" and "))
        },
    },
    Shape {
        name: "XPath or chain",
        language: Language::XPath,
        build: |length| {
            let terms: Vec<String> = (0..length).map(|index| format!("@p{index} = 1")).collect();
            format!("/jcr:root/froe-none/*[{}]", terms.join(" or "))
        },
    },
    Shape {
        name: "XPath path list",
        language: Language::XPath,
        build: |length| {
            let parts: Vec<String> = (0..length).map(|index| format!("a{index}")).collect();
            format!("/jcr:root/froe-none/({})", parts.join("|"))
        },
    },
    Shape {
        name: "XPath nested path unions",
        language: Language::XPath,
        // 2^8 = 256 statements: the deepest power of two within the bound.
        build: |length| {
            format!(
                "/jcr:root/froe-none{}",
                "/(a|b)".repeat(length.ilog2() as usize)
            )
        },
    },
];

/// QL §13.5: at froe's nesting and tree bounds every parser of the image
/// answers without a `StackOverflowError`, on a request thread of the
/// default stack.
fn nesting_bounds(port: u16) {
    let shapes = SHAPES
        .iter()
        .map(|shape| (shape, NESTING_DEPTH_LIMIT))
        .chain(TREE_SHAPES.iter().map(|shape| (shape, TREE_DEPTH_LIMIT)));
    for (shape, bound) in shapes {
        let statement = (shape.build)(bound);
        let answer = oak_query(
            port,
            &ProbeQuery::sql2(&statement).in_language(shape.language),
        );
        if let Some(failure) = &answer.failure {
            assert_ne!(
                failure.thrown.class, "java.lang.StackOverflowError",
                "{} overflows at froe's bound {bound}",
                shape.name
            );
        }
    }
}

/// Settles the specifications' open questions against the pinned image.
#[test]
#[ignore = "requires podman and the pinned apache/sling image"]
fn open_questions_settle_against_oak() {
    const PORT: u16 = 8112;
    const CONTAINER: &str = "froe-query-oracle";
    let volume = PodmanVolume::new(&format!("{CONTAINER}-volume"));
    bootstrap_volume(&format!("{CONTAINER}-bootstrap"), PORT, &volume.name);
    let feature = work_root().join(format!("{CONTAINER}.slingosgifeature"));
    write_feature(&feature, NO_PROPERTY_INDEX_CLEANER);
    let sling = PodmanContainer::run_detached_with_feature(CONTAINER, PORT, &volume.name, &feature);
    wait_for_sling(PORT, CONTAINER);
    install_fixture_probes(PORT);
    install_oracle_probe(PORT);
    content(PORT);
    qe_f5(PORT);
    wait_for_the_async_lane(PORT);
    image_facts(PORT);
    union_ties(PORT);
    measure_counts(PORT);
    excerpts(PORT);
    exception_texts(PORT);
    lucene_sort_missing_values(PORT);
    mixed_joins(PORT);
    compare_equal_values(PORT);
    property_conversions(PORT);
    unique_key_without_entry(PORT);
    xml_chars(PORT);
    escape_texts(PORT);
    nesting_bounds(PORT);
    drop(sling);
    drop(volume);
    let _ = std::fs::remove_file(&feature);
}
