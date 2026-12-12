//! Plan 0013's query interop: the probe that puts one statement through
//! Oak's JCR query API in the booted Sling (`probe/query_probe.jsp`), the
//! fixtures it runs against, the open questions settled with it, and the
//! phases that compare `froe query` with it.
//!
//! The probe answers every case QL §14 marks: any language **(L)**, every
//! column and every row's values with an explicit null **(C)**, the
//! exception class, message and cause chain instead of a 500 **(E)**, and
//! the `EXPLAIN` plan as an ordinary row; with `limit`, `offset` and bind
//! values. Each answer line is a tag and tab-separated fields escaped so
//! any Java string round-trips (`\\`, `\t`, `\n`, `\r`, `\uXXXX` for the
//! remaining control characters and unpaired surrogates, `\N` for null).

use super::*;

pub(crate) mod fixtures;
mod lane_wait;
pub(crate) mod oracle;
pub(crate) mod phases;

/// The probe's source.
const QUERY_PROBE: &str = include_str!("../probe/query_probe.jsp");

/// The probe's script folder: `POST.jsp` there answers the resource below.
/// Not `/apps/froe/query`, where the older JCR-SQL2-only probe
/// (`sling_install_query_probe`) lives, so both can be installed at once.
const QUERY_SCRIPT_FOLDER: &str = "/apps/froe/oakquery";

/// The resource the probe is requested through.
pub(crate) const QUERY_RESOURCE: &str = "/content/froe-oak-query-probe";

/// A query language, by the name `QueryManager.createQuery` takes (QL §1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Language {
    /// `JCR-SQL2`.
    Sql2,
    /// `xpath`.
    XPath,
    /// `sql`, JCR 1.0 SQL.
    Sql,
}

impl Language {
    /// The JCR name of the language.
    pub(crate) const fn jcr_name(self) -> &'static str {
        match self {
            Self::Sql2 => "JCR-SQL2",
            Self::XPath => "xpath",
            Self::Sql => "sql",
        }
    }
}

/// What the probe prints for each row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// `Row.getValues()`.
    Rows,
    /// `Row.getPath(selector)` for every selector.
    Paths,
    /// `Row.getValue("plan")` and `Row.getValue("statement")`, by name:
    /// for `EXPLAIN`, `getColumnNames()` answers the explained query's
    /// columns (observed in the pinned image), not QL §12.5's `plan` and
    /// `statement`.
    Explain,
}

/// One statement for the probe.
#[derive(Clone, Debug)]
pub(crate) struct ProbeQuery<'a> {
    pub(crate) statement: &'a str,
    pub(crate) language: Language,
    pub(crate) mode: Mode,
    pub(crate) limit: Option<i64>,
    pub(crate) offset: Option<i64>,
    /// `(name, PropertyType name, value)`, bound in order.
    pub(crate) bindings: Vec<(&'a str, &'a str, &'a str)>,
}

impl<'a> ProbeQuery<'a> {
    /// A JCR-SQL2 statement, rows mode, no limit, offset or bindings.
    pub(crate) fn sql2(statement: &'a str) -> Self {
        Self {
            statement,
            language: Language::Sql2,
            mode: Mode::Rows,
            limit: None,
            offset: None,
            bindings: Vec::new(),
        }
    }

    /// The same statement in `language`.
    pub(crate) fn in_language(mut self, language: Language) -> Self {
        self.language = language;
        self
    }

    /// The same, printing paths instead of values.
    pub(crate) fn paths(mut self) -> Self {
        self.mode = Mode::Paths;
        self
    }

    /// The same, reading an `EXPLAIN` row's `plan` and `statement`.
    pub(crate) fn explain(mut self) -> Self {
        self.mode = Mode::Explain;
        self
    }

    /// The same with `Query.setLimit` and `Query.setOffset`.
    pub(crate) fn window(mut self, limit: Option<i64>, offset: Option<i64>) -> Self {
        self.limit = limit;
        self.offset = offset;
        self
    }

    /// The same with one more bind value.
    pub(crate) fn bind(mut self, name: &'a str, property_type: &'a str, value: &'a str) -> Self {
        self.bindings.push((name, property_type, value));
        self
    }
}

/// A row value: its `PropertyType` name and `Value.getString()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    pub(crate) property_type: String,
    pub(crate) text: String,
}

/// Where Oak raised an exception (the probe's stages).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// `createQuery`, `bindValue`, `setLimit`, `setOffset`.
    Prepare,
    /// `execute`, `getColumnNames`, `getSelectorNames`, `getRows`.
    Execute,
    /// `hasNext`, `nextRow` and the row's own calls.
    Iterate,
}

/// One throwable: class name and `getMessage()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Thrown {
    pub(crate) class: String,
    pub(crate) message: Option<String>,
}

impl std::fmt::Display for Thrown {
    /// `Throwable.toString()`.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.message {
            Some(message) => write!(formatter, "{}: {message}", self.class),
            None => formatter.write_str(&self.class),
        }
    }
}

/// What Oak threw instead of finishing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) stage: Stage,
    pub(crate) thrown: Thrown,
    /// The cause chain below it, outermost first.
    pub(crate) causes: Vec<Thrown>,
}

/// Oak's answer to one statement.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OakAnswer {
    /// `getColumnNames()`, empty when Oak failed before them.
    pub(crate) columns: Vec<String>,
    /// `getSelectorNames()`, empty when Oak failed before them.
    pub(crate) selectors: Vec<String>,
    /// Rows mode: each row's values, `None` for a null.
    pub(crate) rows: Vec<Vec<Option<Cell>>>,
    /// Paths mode: each row's path per selector, `None` for a null.
    pub(crate) paths: Vec<Vec<Option<String>>>,
    /// `None` when the iteration ended normally.
    pub(crate) failure: Option<Failure>,
}

impl OakAnswer {
    /// The answer of a statement Oak must answer without an exception.
    pub(crate) fn expect_success(self, statement: &str) -> Self {
        if let Some(failure) = &self.failure {
            panic!("Oak threw on {statement:?}: {failure:?}");
        }
        self
    }

    /// The values of the column `name` in every row, `getString()` or
    /// `None`.
    pub(crate) fn column(&self, name: &str) -> Vec<Option<String>> {
        let index = self
            .columns
            .iter()
            .position(|column| column == name)
            .unwrap_or_else(|| panic!("no column {name:?} in {:?}", self.columns));
        self.rows
            .iter()
            .map(|row| row[index].as_ref().map(|cell| cell.text.clone()))
            .collect()
    }
}

/// Reverses the probe's `esc`, into the text a Java caller prints: an
/// unpaired surrogate (which the probe escapes as `\uXXXX`) becomes `?`,
/// as the image's UTF-8 encoder writes it and `froe query` prints it
/// (`froe::java_text::JavaText::printed`).
pub(crate) fn unescape(field: &str) -> Option<String> {
    if field == "\\N" {
        return None;
    }
    let mut units: Vec<u16> = Vec::with_capacity(field.len());
    let mut characters = field.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            let mut buffer = [0u16; 2];
            units.extend_from_slice(character.encode_utf16(&mut buffer));
            continue;
        }
        let escape = characters
            .next()
            .unwrap_or_else(|| panic!("a dangling escape in {field:?}"));
        units.push(match escape {
            '\\' => u16::from(b'\\'),
            't' => u16::from(b'\t'),
            'n' => u16::from(b'\n'),
            'r' => u16::from(b'\r'),
            'u' => {
                let hex: String = characters.by_ref().take(4).collect();
                u16::from_str_radix(&hex, 16)
                    .unwrap_or_else(|_| panic!("a bad \\u escape in {field:?}"))
            }
            other => panic!("an unknown escape \\{other} in {field:?}"),
        });
    }
    Some(froe::java_text::printed_units(&units))
}

fn unescape_all(fields: &[&str]) -> Vec<Option<String>> {
    fields.iter().map(|field| unescape(field)).collect()
}

fn names(fields: &[&str], line: &str) -> Vec<String> {
    unescape_all(fields)
        .into_iter()
        .map(|name| name.unwrap_or_else(|| panic!("a null name in {line:?}")))
        .collect()
}

fn thrown(class: &str, message: &str) -> Thrown {
    Thrown {
        class: unescape(class).expect("an exception has a class"),
        message: unescape(message),
    }
}

/// Parses the probe's answer.
pub(crate) fn parse_answer(body: &str) -> OakAnswer {
    let mut answer = OakAnswer::default();
    let mut done = false;
    for line in body.lines().filter(|line| !line.is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        let rest = &fields[1..];
        match fields[0] {
            "columns" => answer.columns = names(rest, line),
            "selectors" => answer.selectors = names(rest, line),
            "row" => answer.rows.push(
                unescape_all(rest)
                    .into_iter()
                    .map(|cell| {
                        cell.map(|cell| {
                            let (property_type, text) = cell
                                .split_once(':')
                                .unwrap_or_else(|| panic!("an untyped cell in {line:?}"));
                            Cell {
                                property_type: property_type.to_owned(),
                                text: text.to_owned(),
                            }
                        })
                    })
                    .collect(),
            ),
            "path" => answer.paths.push(unescape_all(rest)),
            "done" => {
                let count: usize = rest[0].parse().expect("a row count");
                assert_eq!(
                    count,
                    answer.rows.len() + answer.paths.len(),
                    "the probe's count disagrees with its rows:\n{body}"
                );
                done = true;
            }
            "exception" => {
                let stage = match rest[0] {
                    "prepare" => Stage::Prepare,
                    "execute" => Stage::Execute,
                    "iterate" => Stage::Iterate,
                    other => panic!("an unknown stage {other:?}"),
                };
                answer.failure = Some(Failure {
                    stage,
                    thrown: thrown(rest[1], rest[2]),
                    causes: Vec::new(),
                });
            }
            "cause" => answer
                .failure
                .as_mut()
                .unwrap_or_else(|| panic!("a cause without an exception:\n{body}"))
                .causes
                .push(thrown(rest[0], rest[1])),
            _ => panic!("the query probe answered an unknown line {line:?}:\n{body}"),
        }
    }
    assert!(
        done != answer.failure.is_some(),
        "the query probe neither finished nor threw:\n{body}"
    );
    answer
}

/// Uploads the probe and creates the resource that runs it.
pub(crate) fn install_query_probe(port: u16) {
    sling_post_fields(
        port,
        QUERY_SCRIPT_FOLDER,
        &[("jcr:primaryType", "sling:Folder")],
    );
    let file = std::env::temp_dir().join(format!(
        "froe-oak-query-probe-{}-POST.jsp",
        std::process::id()
    ));
    std::fs::write(&file, QUERY_PROBE).expect("write the probe source");
    // No trailing slash: Sling would generate the node name instead.
    let output = Command::new("curl")
        .args(["-s", "-m", "120", "-u", "admin:admin"])
        .args(["-w", "\nHTTP %{http_code}", "-F"])
        .arg(format!("POST.jsp=@{}", file.display()))
        .arg(format!("http://localhost:{port}{QUERY_SCRIPT_FOLDER}"))
        .output()
        .expect("upload the query probe");
    let _ = std::fs::remove_file(&file);
    let response = String::from_utf8_lossy(&output.stdout);
    assert!(
        response.contains("\nHTTP 2"),
        "installing the query probe failed:\n{response}"
    );
    sling_post_fields(
        port,
        QUERY_RESOURCE,
        &[
            ("jcr:primaryType", "nt:unstructured"),
            ("sling:resourceType", "froe/oakquery"),
        ],
    );
}

/// The `bind` parameter: `name\ttype\tvalue`, name and value base64.
fn bind_parameter(bindings: &[(&str, &str, &str)]) -> String {
    bindings
        .iter()
        .map(|(name, property_type, value)| {
            format!(
                "{}\t{property_type}\t{}",
                base64(name.as_bytes()),
                base64(value.as_bytes())
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One `--data-urlencode` argument for the probe. A value comes from a
/// file in `directory`, so no character of a statement is read by curl or
/// a shell; an empty value is sent inline as `name=`. From an empty file
/// curl sends nothing at all, not even `name=`, so the body holds `&&`,
/// and Sling then drops the parameter after it: with `bind` empty, Oak
/// never saw `limit` (observed in the pinned image by the limit-planning
/// follow-up to task 1371 of plan 0013).
fn probe_parameter(directory: &Path, name: &str, value: &str) -> String {
    if value.is_empty() {
        return format!("{name}=");
    }
    let file = directory.join(name);
    std::fs::write(&file, value).expect("write a probe parameter");
    format!("{name}@{}", file.display())
}

/// Runs one statement through the probe and parses Oak's answer.
pub(crate) fn oak_query(port: u16, query: &ProbeQuery<'_>) -> OakAnswer {
    let directory = work_root().join(format!("query-probe-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("create the request directory");
    let mut parameters = vec![
        ("statement", query.statement.to_owned()),
        ("language", query.language.jcr_name().to_owned()),
        (
            "mode",
            match query.mode {
                Mode::Rows => "rows",
                Mode::Paths => "paths",
                Mode::Explain => "explain",
            }
            .to_owned(),
        ),
        ("bind", bind_parameter(&query.bindings)),
    ];
    if let Some(limit) = query.limit {
        parameters.push(("limit", limit.to_string()));
    }
    if let Some(offset) = query.offset {
        parameters.push(("offset", offset.to_string()));
    }
    let mut command = Command::new("curl");
    command.args(["-s", "-m", "900", "-u", "admin:admin"]);
    command.args(["-w", "\nHTTP %{http_code}"]);
    // Sling decodes parameters as ISO-8859-1 unless told.
    command.args(["--data-urlencode", "_charset_=UTF-8"]);
    for (name, value) in &parameters {
        command
            .arg("--data-urlencode")
            .arg(probe_parameter(&directory, name, value));
    }
    command.arg(format!("http://localhost:{port}{QUERY_RESOURCE}.html"));
    let output = command.output().expect("run the query probe");
    let _ = std::fs::remove_dir_all(&directory);
    let response = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, status) = response
        .rsplit_once("\nHTTP ")
        .unwrap_or_else(|| panic!("the query probe did not answer:\n{response}"));
    assert!(
        status.trim() == "200",
        "the query probe broke (HTTP {}) on {:?}:\n{}",
        status.trim(),
        query.statement,
        &body[..body.len().min(4000)]
    );
    parse_answer(body)
}

/// The smoke test's content: three children of one parent, one value
/// carrying every character the escaping must carry.
const SMOKE_PARENT: &str = "/content/froe-query-smoke";

/// A value with a tab, a newline, a backslash and non-ASCII text.
const SMOKE_AWKWARD: &str = "tab\there\nline\\back \u{e9}\u{1f600}";

fn smoke_content(port: u16) {
    sling_post_fields(
        port,
        SMOKE_PARENT,
        &[("jcr:primaryType", "nt:unstructured")],
    );
    for (name, p) in [("a", "a"), ("b", "b"), ("c", "c")] {
        sling_post_fields(
            port,
            &format!("{SMOKE_PARENT}/{name}"),
            &[("jcr:primaryType", "nt:unstructured"), ("p", p)],
        );
    }
    sling_post_fields(
        port,
        &format!("{SMOKE_PARENT}/a"),
        // Without `_charset_` Sling decodes the multipart value as
        // ISO-8859-1 and stores mojibake.
        &[("_charset_", "UTF-8"), ("awkward", SMOKE_AWKWARD)],
    );
}

/// Each of the probe's modes answers in the pinned image: a known row in
/// each language, a known column set with a null and an escaped value,
/// limit, offset and a bind value, a known exception, an explain plan.
fn smoke(port: u16) {
    let a = format!("{SMOKE_PARENT}/a");

    // (L): a known row in each language.
    let root = oak_query(port, &ProbeQuery::sql2("SELECT * FROM [rep:root]").paths());
    assert_eq!(root.paths, vec![vec![Some("/".to_owned())]], "{root:?}");
    let xpath = format!("/jcr:root{SMOKE_PARENT}/*[@p = 'a']");
    let answer = oak_query(
        port,
        &ProbeQuery::sql2(&xpath)
            .in_language(Language::XPath)
            .paths(),
    )
    .expect_success(&xpath);
    assert_eq!(answer.paths, vec![vec![Some(a.clone())]], "{answer:?}");
    let sql =
        format!("SELECT * FROM nt:unstructured WHERE jcr:path LIKE '{SMOKE_PARENT}/%' AND p = 'a'");
    let answer = oak_query(
        port,
        &ProbeQuery::sql2(&sql).in_language(Language::Sql).paths(),
    )
    .expect_success(&sql);
    assert_eq!(answer.paths, vec![vec![Some(a.clone())]], "{answer:?}");

    // (C): the column set, a null, an escaped value and its type.
    let columns = format!(
        "SELECT [jcr:path], [p], [awkward], [missing] FROM [nt:unstructured] AS s \
         WHERE ISCHILDNODE(s, '{SMOKE_PARENT}') AND s.[p] = 'a'"
    );
    let answer = oak_query(port, &ProbeQuery::sql2(&columns)).expect_success(&columns);
    assert_eq!(answer.columns, ["jcr:path", "p", "awkward", "missing"]);
    assert_eq!(answer.selectors, ["s"]);
    let cell = |property_type: &str, text: &str| {
        Some(Cell {
            property_type: property_type.to_owned(),
            text: text.to_owned(),
        })
    };
    assert_eq!(
        answer.rows,
        vec![vec![
            // Observed in the pinned image: through `Row.getValues()` the
            // `jcr:path` column is a `String`, although Oak's own
            // `PropertyValue` is a `PATH` (QL §12.2).
            cell("String", &a),
            cell("String", "a"),
            cell("String", SMOKE_AWKWARD),
            None,
        ]],
        "{answer:?}"
    );

    // Limit, offset and a bind value: of a, b, c at or above $v = 'a',
    // ordered, the second.
    let window = format!(
        "SELECT [p] FROM [nt:unstructured] AS s \
         WHERE ISCHILDNODE(s, '{SMOKE_PARENT}') AND s.[p] >= $v ORDER BY s.[p]"
    );
    let answer = oak_query(
        port,
        &ProbeQuery::sql2(&window)
            .bind("v", "String", "a")
            .window(Some(1), Some(1)),
    )
    .expect_success(&window);
    assert_eq!(answer.column("p"), [Some("b".to_owned())], "{answer:?}");
    // The same window without a bind value: the probe's empty `bind`
    // must not swallow `limit` (`probe_parameter`).
    let literal = window.replace("$v", "'a'");
    let answer = oak_query(port, &ProbeQuery::sql2(&literal).window(Some(1), Some(1)))
        .expect_success(&literal);
    assert_eq!(answer.column("p"), [Some("b".to_owned())], "{answer:?}");

    // (E): QL §1.3 and §5.1's text for `select * fro`.
    let answer = oak_query(port, &ProbeQuery::sql2("select * fro"));
    let failure = answer.failure.expect("Oak refuses `select * fro`");
    let parse = "Query: select * fr(*)o; expected: FROM";
    assert_eq!(
        failure.thrown.to_string(),
        format!("javax.jcr.query.InvalidQueryException: java.text.ParseException: {parse}"),
        "{failure:?}"
    );
    assert_eq!(
        failure.causes.first().map(ToString::to_string),
        Some(format!("java.text.ParseException: {parse}")),
        "{failure:?}"
    );
    assert!(answer.rows.is_empty() && answer.columns.is_empty());
    eprintln!("  (E) at {:?}: {}", failure.stage, failure.thrown);

    // EXPLAIN: one row of `plan` and `statement` (QL §12.5). Through
    // `getValues()` the row holds those two values, while the columns
    // `getColumnNames()` answers are the explained query's (observed).
    let explained =
        format!("SELECT * FROM [nt:unstructured] AS s WHERE ISCHILDNODE(s, '{SMOKE_PARENT}')");
    let explain = format!("EXPLAIN {explained}");
    let by_position = oak_query(port, &ProbeQuery::sql2(&explain)).expect_success(&explain);
    assert_eq!(
        by_position.columns,
        ["s.jcr:primaryType"],
        "{by_position:?}"
    );
    let answer = oak_query(port, &ProbeQuery::sql2(&explain).explain()).expect_success(&explain);
    assert_eq!(answer.rows, by_position.rows, "{answer:?}");
    let [row] = answer.rows.as_slice() else {
        panic!("EXPLAIN answers one row: {answer:?}");
    };
    let text = |cell: &Option<Cell>| cell.as_ref().map(|cell| cell.text.clone());
    assert_eq!(text(&row[1]), Some(explained), "{answer:?}");
    let plan = text(&row[0]).expect("a plan");
    assert!(
        plan.starts_with("[nt:unstructured] as [s] /* "),
        "the plan: {plan:?}"
    );
    eprintln!("  explain plan: {plan:?}");
}

/// The probe answers each mode in the pinned image, on a fresh Sling.
#[test]
#[ignore = "requires podman and the pinned apache/sling image"]
fn query_probe_smoke() {
    const PORT: u16 = 8110;
    const CONTAINER: &str = "froe-query-probe-smoke";
    let volume = PodmanVolume::new(&format!("{CONTAINER}-volume"));
    // A first boot lays out the repository; the probed boot then starts on
    // it, as every other phase's does.
    bootstrap_volume(&format!("{CONTAINER}-bootstrap"), PORT, &volume.name);
    let feature = work_root().join(format!("{CONTAINER}.slingosgifeature"));
    write_feature(&feature, NO_PROPERTY_INDEX_CLEANER);
    let sling = PodmanContainer::run_detached_with_feature(CONTAINER, PORT, &volume.name, &feature);
    wait_for_sling(PORT, CONTAINER);
    install_query_probe(PORT);
    smoke_content(PORT);
    smoke(PORT);
    drop(sling);
    drop(volume);
    let _ = std::fs::remove_file(&feature);
}

#[cfg(test)]
mod tests {
    use super::*;

    // An empty value goes inline: from an empty file curl sends nothing,
    // and Sling then drops the next parameter (`probe_parameter`).
    #[test]
    fn an_empty_probe_parameter_is_sent_inline() {
        let directory =
            std::env::temp_dir().join(format!("froe-probe-parameter-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("create the directory");
        assert_eq!(probe_parameter(&directory, "bind", ""), "bind=");
        assert!(!directory.join("bind").exists());
        let limit = probe_parameter(&directory, "limit", "70");
        assert_eq!(
            limit,
            format!("limit@{}", directory.join("limit").display())
        );
        assert_eq!(
            std::fs::read_to_string(directory.join("limit")).expect("read the value"),
            "70"
        );
        let _ = std::fs::remove_dir_all(&directory);
    }
}
