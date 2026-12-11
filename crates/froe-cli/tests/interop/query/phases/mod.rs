//! The query phases: `froe query` against the query probe, case by case.
//!
//! Every phase runs its cases the same way (QL §14, QE §14, QI §8):
//!
//! 1. run each case through the probe against a running Sling
//!    ([`oak_answers`]);
//! 2. stop Sling and copy its store ([`query_store_from_volume`]);
//! 3. run `froe query` on the copy for each case ([`froe_query`]);
//! 4. compare the two ([`compare_cases`]): the column names, the rows in
//!    order, every value as Oak's `Value.getString()` (so `jcr:score` as
//!    `Double.toString`, a multi-valued value joined with `" "`, QL §12.9),
//!    the `EXPLAIN` row, and the exception text the JCR caller sees
//!    (`<class>: <message>`, QL §1.3) after the rows Oak produced before
//!    it. Each failing case reports its first difference with both outputs;
//!    the phase fails naming every failing case, so none hides behind
//!    another.
//!
//! [`compare_phase`] does all four. Cases select `[jcr:path]` (or
//! `s.[jcr:path]` per selector) where they compare paths: `froe query`
//! prints columns and rows only (SCOPE's command-line decision), so the
//! probe's paths mode has no counterpart, while Oak returns `jcr:path`
//! through `Row.getValues()` as a `String` (observed in the pinned image).
//!
//! `froe query`'s standard output is read as SCOPE's text format fixes it:
//! a line of column names, then a line per row, values tab-separated, `\t`,
//! `\n` and `\\` escaped, a null as `\N`. Values are compared as text,
//! because the text format carries no type.
//!
//! The phases, one module each, filled by their owners:
//!
//! | Module | Cases | Owner |
//! | --- | --- | --- |
//! | [`languages`] | QL §14 1–38 | `prove-the-languages-against-oak` (1368) |
//! | [`engine`] | QE §14 1–45, QI §8.1 1–19 | `prove-the-engine-and-property-indexes` (1369) |
//! | [`lucene`] | QI §8.2 1–18, §8.3 1–16 | `prove-lucene-planning-and-full-text` (1370) |
//! | [`scoring`] | QI §8.4 1–15 | `prove-lucene-scoring` (1371) |
//! | [`auxiliary`] | QI §8.5 1–18 | `prove-the-auxiliary-features` (1372) |

use super::*;

pub(crate) mod auxiliary;
pub(crate) mod engine;
pub(crate) mod languages;
pub(crate) mod lucene;
pub(crate) mod scoring;

/// One specification case: its name, as the specification cites it, and
/// the statement both Oak and froe answer.
#[derive(Clone, Debug)]
pub(crate) struct QueryCase<'a> {
    /// The citation, such as `QL §14 #7` or `QI §8.4 #2`.
    pub(crate) name: &'a str,
    /// The statement, language, limit, offset and bind values. Its mode is
    /// [`Mode::Rows`] or [`Mode::Explain`]; see the module documentation
    /// for [`Mode::Paths`].
    pub(crate) query: ProbeQuery<'a>,
}

impl<'a> QueryCase<'a> {
    /// The case `name` running `query`.
    pub(crate) const fn new(name: &'a str, query: ProbeQuery<'a>) -> Self {
        Self { name, query }
    }
}

/// What one `froe query` run printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FroeOutput {
    /// The exit code; `None` when a signal ended the process.
    pub(crate) code: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// What either side's answer reduces to for the comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Transcript {
    /// The column names; `None` when the statement failed before them.
    columns: Option<Vec<String>>,
    /// Each row's values as text, `None` for a null.
    rows: Vec<Vec<Option<String>>>,
    /// The exception the caller sees, `<class>: <message>`.
    exception: Option<String>,
}

/// Runs every case through the probe, in order. The probe must be
/// installed ([`install_query_probe`]) and the fixtures built.
pub(crate) fn oak_answers(port: u16, cases: &[QueryCase<'_>]) -> Vec<OakAnswer> {
    cases
        .iter()
        .map(|case| {
            assert!(
                case.query.mode != Mode::Paths,
                "{}: froe query prints no per-selector paths; select [jcr:path] instead",
                case.name
            );
            oak_query(port, &case.query)
        })
        .collect()
}

/// Copies the segment store of the stopped Sling's `volume` to the
/// phase's work directory and returns its path.
pub(crate) fn query_store_from_volume(volume: &str, phase: &str) -> PathBuf {
    let store = work_root()
        .join(format!("query-{phase}"))
        .join("segmentstore");
    store_from_volume(volume, &store);
    store
}

/// Runs `froe query` for `query` on `store`, in text format, reading
/// external blobs from `data_store` when given.
pub(crate) fn froe_query(
    store: &Path,
    data_store: Option<&Path>,
    query: &ProbeQuery<'_>,
) -> FroeOutput {
    let arguments = froe_query_arguments(store, data_store, query);
    let start = Instant::now();
    let output = Command::new(froe_bin())
        .args(&arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap_or_else(|error| panic!("failed to spawn froe {arguments:?}: {error}"));
    let elapsed = start.elapsed();
    let output = FroeOutput {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    };
    let timeout = froe_timeout();
    assert!(
        elapsed < timeout,
        "froe {arguments:?} took {elapsed:?}, over the {timeout:?} hang-detector ceiling; \
         raise FROE_INTEROP_COMMAND_TIMEOUT_SECONDS if the fixture is simply large\n{output:?}"
    );
    output
}

/// The command line for [`froe_query`]: SCOPE's `froe query` options,
/// every bind value typed (`NAME=TYPE:VALUE`, the type as JCR's
/// `PropertyType` name), and `--` before the store and statement.
fn froe_query_arguments(
    store: &Path,
    data_store: Option<&Path>,
    query: &ProbeQuery<'_>,
) -> Vec<String> {
    let language = match query.language {
        Language::Sql2 => "sql2",
        Language::Sql => "sql",
        Language::XPath => "xpath",
    };
    let mut arguments: Vec<String> = ["query", "--format", "text", "--language", language]
        .map(str::to_owned)
        .to_vec();
    if let Some(limit) = query.limit {
        arguments.extend(["--limit".to_owned(), limit.to_string()]);
    }
    if let Some(offset) = query.offset {
        arguments.extend(["--offset".to_owned(), offset.to_string()]);
    }
    for (name, property_type, value) in &query.bindings {
        arguments.extend([
            "--bind".to_owned(),
            format!("{name}={property_type}:{value}"),
        ]);
    }
    if let Some(data_store) = data_store {
        arguments.extend(["--data-store".to_owned(), data_store.display().to_string()]);
    }
    arguments.extend([
        "--".to_owned(),
        store.display().to_string(),
        query.statement.to_owned(),
    ]);
    arguments
}

/// Runs every case through `froe query` on `store` and compares it with
/// Oak's answer at the same position; panics naming every case that
/// differs, each with its first difference and both outputs.
pub(crate) fn compare_cases(
    phase: &str,
    store: &Path,
    data_store: Option<&Path>,
    cases: &[QueryCase<'_>],
    answers: &[OakAnswer],
) {
    assert_eq!(cases.len(), answers.len(), "one Oak answer per case");
    let failures: Vec<String> = cases
        .iter()
        .zip(answers)
        .filter_map(|(case, oak)| {
            let froe = froe_query(store, data_store, &case.query);
            let verdict = compare_case(case, oak, &froe);
            eprintln!(
                "  {phase} {}: {}",
                case.name,
                if verdict.is_ok() { "same" } else { "DIFFERENT" }
            );
            verdict.err()
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{phase}: {} of {} cases differ from Oak\n\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n\n")
    );
}

/// The whole procedure for a phase whose Sling is up with the probe
/// installed and the fixtures built: Oak's answers, then Sling stopped,
/// its store copied, and `froe query` compared on the copy.
#[allow(
    dead_code,
    reason = "the phases call it once their owners (1368–1372) add their cases"
)]
pub(crate) fn compare_phase(
    phase: &str,
    port: u16,
    sling: PodmanContainer,
    volume: &PodmanVolume,
    cases: &[QueryCase<'_>],
) {
    let answers = oak_answers(port, cases);
    drop(sling);
    let store = query_store_from_volume(&volume.name, phase);
    compare_cases(phase, &store, None, cases, &answers);
}

/// Compares one case; the error is the report of its first difference.
pub(crate) fn compare_case(
    case: &QueryCase<'_>,
    oak: &OakAnswer,
    froe: &FroeOutput,
) -> Result<(), String> {
    let expected = oak_transcript(oak);
    let difference = match froe_transcript(froe) {
        Ok(actual) => first_difference(&expected, &actual),
        Err(unreadable) => Some(unreadable),
    };
    let Some(difference) = difference else {
        return Ok(());
    };
    Err(format!(
        "{name}: {difference}\n\
         {language} statement: {statement:?}, limit {limit:?}, offset {offset:?}, \
         bindings {bindings:?}\n\
         --- Oak (as froe's text format) ---\n{oak}\
         --- froe (exit {code:?}) ---\nstdout:\n{stdout}stderr:\n{stderr}",
        name = case.name,
        language = case.query.language.jcr_name(),
        statement = case.query.statement,
        limit = case.query.limit,
        offset = case.query.offset,
        bindings = case.query.bindings,
        oak = render(&expected),
        code = froe.code,
        stdout = froe.stdout,
        stderr = froe.stderr,
    ))
}

/// Oak's answer as a transcript: in explain mode the rows are already the
/// `plan` and `statement` values.
fn oak_transcript(oak: &OakAnswer) -> Transcript {
    let failed_before_columns = oak.columns.is_empty() && oak.failure.is_some();
    Transcript {
        columns: (!failed_before_columns).then(|| oak.columns.clone()),
        rows: oak
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.as_ref().map(|cell| cell.text.clone()))
                    .collect()
            })
            .collect(),
        exception: oak
            .failure
            .as_ref()
            .map(|failure| failure.thrown.to_string()),
    }
}

/// `froe query`'s output as a transcript, or why it cannot be read.
fn froe_transcript(froe: &FroeOutput) -> Result<Transcript, String> {
    let exception = match froe.code {
        None => return Err("froe query was ended by a signal".to_owned()),
        Some(0) if froe.stderr.is_empty() => None,
        Some(0) => return Err("froe query succeeded but wrote to standard error".to_owned()),
        Some(_) => Some(
            froe.stderr
                .strip_suffix('\n')
                .unwrap_or(&froe.stderr)
                .to_owned(),
        ),
    };
    if froe.stdout.is_empty() {
        return Ok(Transcript {
            columns: None,
            rows: Vec::new(),
            exception,
        });
    }
    let body = froe
        .stdout
        .strip_suffix('\n')
        .ok_or("froe query's standard output does not end with a newline")?;
    let mut lines = body.split('\n');
    let header = lines.next().unwrap_or_default();
    let columns = parse_text_line(header)?
        .into_iter()
        .map(|name| name.ok_or_else(|| format!("a null column name in {header:?}")))
        .collect::<Result<_, _>>()?;
    let rows = lines.map(parse_text_line).collect::<Result<_, _>>()?;
    Ok(Transcript {
        columns: Some(columns),
        rows,
        exception,
    })
}

/// One line of froe's text format: tab-separated fields, `\N` a null.
fn parse_text_line(line: &str) -> Result<Vec<Option<String>>, String> {
    line.split('\t').map(unescape_text_field).collect()
}

/// Reverses froe's text escaping: `\\`, `\t`, `\n`, `\r`, and `\uXXXX`
/// for a sanitized control character; `\N` alone is a null.
fn unescape_text_field(field: &str) -> Result<Option<String>, String> {
    if field == "\\N" {
        return Ok(None);
    }
    let mut text = String::with_capacity(field.len());
    let mut characters = field.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            text.push(character);
            continue;
        }
        match characters.next() {
            Some('\\') => text.push('\\'),
            Some('t') => text.push('\t'),
            Some('n') => text.push('\n'),
            Some('r') => text.push('\r'),
            Some('u') => {
                let hex: String = characters.by_ref().take(4).collect();
                let unit = u32::from_str_radix(&hex, 16)
                    .ok()
                    .filter(|_| hex.len() == 4)
                    .and_then(char::from_u32)
                    .ok_or_else(|| format!("a bad \\u escape in froe's field {field:?}"))?;
                text.push(unit);
            }
            other => {
                return Err(format!(
                    "an unknown escape {other:?} in froe's field {field:?}"
                ));
            }
        }
    }
    Ok(Some(text))
}

/// Escapes one value as froe's text format does.
fn escape_text_field(value: Option<&str>) -> String {
    let Some(value) = value else {
        return "\\N".to_owned();
    };
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// A transcript in froe's text format, the exception on its own line.
fn render(transcript: &Transcript) -> String {
    let mut text = String::new();
    let mut line = |fields: Vec<String>| {
        text.push_str(&fields.join("\t"));
        text.push('\n');
    };
    if let Some(columns) = &transcript.columns {
        line(
            columns
                .iter()
                .map(|name| escape_text_field(Some(name)))
                .collect(),
        );
    }
    for row in &transcript.rows {
        line(
            row.iter()
                .map(|value| escape_text_field(value.as_deref()))
                .collect(),
        );
    }
    if let Some(exception) = &transcript.exception {
        text.push_str("exception: ");
        text.push_str(exception);
        text.push('\n');
    }
    text
}

/// The first place the two transcripts disagree, in reading order.
fn first_difference(oak: &Transcript, froe: &Transcript) -> Option<String> {
    if oak.columns != froe.columns {
        return Some(format!(
            "the column names differ: Oak {:?}, froe {:?}",
            oak.columns, froe.columns
        ));
    }
    let columns = oak.columns.as_deref().unwrap_or_default();
    for (index, (oak_row, froe_row)) in oak.rows.iter().zip(&froe.rows).enumerate() {
        if oak_row.len() != froe_row.len() {
            return Some(format!(
                "row {} has {} values from Oak, {} from froe",
                index + 1,
                oak_row.len(),
                froe_row.len()
            ));
        }
        let differing = oak_row.iter().zip(froe_row).position(|(a, b)| a != b);
        if let Some(position) = differing {
            return Some(format!(
                "row {}, value {} ({}): Oak {:?}, froe {:?}",
                index + 1,
                position + 1,
                columns
                    .get(position)
                    .map_or("beyond the columns", String::as_str),
                oak_row[position],
                froe_row[position]
            ));
        }
    }
    if oak.rows.len() != froe.rows.len() {
        return Some(format!(
            "Oak returned {} rows, froe {}",
            oak.rows.len(),
            froe.rows.len()
        ));
    }
    (oak.exception != froe.exception).then(|| {
        format!(
            "the exceptions differ: Oak {:?}, froe {:?}",
            oak.exception, froe.exception
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(statement: &'static str) -> QueryCase<'static> {
        QueryCase::new("a case", ProbeQuery::sql2(statement))
    }

    fn froe_output(code: i32, stdout: &str, stderr: &str) -> FroeOutput {
        FroeOutput {
            code: Some(code),
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }
    }

    fn oak_rows(columns: &[&str], rows: &[&[Option<&str>]]) -> OakAnswer {
        let cell = |text: &&str| Cell {
            property_type: "String".to_owned(),
            text: (*text).to_owned(),
        };
        OakAnswer {
            columns: columns.iter().map(|&name| name.to_owned()).collect(),
            selectors: vec!["s".to_owned()],
            rows: rows
                .iter()
                .map(|row| row.iter().map(|value| value.as_ref().map(cell)).collect())
                .collect(),
            ..OakAnswer::default()
        }
    }

    fn failure(stage: Stage, class: &str, message: &str) -> Failure {
        Failure {
            stage,
            thrown: Thrown {
                class: class.to_owned(),
                message: Some(message.to_owned()),
            },
            causes: Vec::new(),
        }
    }

    #[test]
    fn the_same_rows_escaped_and_null_compare_equal() {
        let oak = oak_rows(
            &["jcr:path", "p", "jcr:score"],
            &[
                &[Some("/a"), Some("tab\there\\ \u{e9}"), Some("0.5")],
                &[Some("/b"), None, Some("1.0E-4")],
            ],
        );
        let froe = froe_output(
            0,
            "jcr:path\tp\tjcr:score\n/a\ttab\\there\\\\ \u{e9}\t0.5\n/b\t\\N\t1.0E-4\n",
            "",
        );
        assert_eq!(compare_case(&case("SELECT"), &oak, &froe), Ok(()));
        assert_eq!(render(&oak_transcript(&oak)), froe.stdout);
    }

    #[test]
    fn the_first_differing_value_is_named_with_both_outputs() {
        let oak = oak_rows(&["p"], &[&[Some("a")], &[Some("b")]]);
        let froe = froe_output(0, "p\na\nc\n", "");
        let report = compare_case(&case("SELECT [p]"), &oak, &froe).unwrap_err();
        assert!(
            report.starts_with("a case: row 2, value 1 (p): Oak Some(\"b\"), froe Some(\"c\")\n"),
            "{report}"
        );
        assert!(report.contains("--- Oak (as froe's text format) ---\np\na\nb\n"));
        assert!(report.contains("stdout:\np\na\nc\n"));
    }

    #[test]
    fn order_count_columns_and_a_null_against_empty_text_all_differ() {
        let oak = oak_rows(&["p"], &[&[Some("a")], &[Some("b")]]);
        for stdout in [
            "p\nb\na\n",
            "p\na\n",
            "q\na\nb\n",
            "p\na\n\\N\n",
            "p\na\nb\nc\n",
        ] {
            let froe = froe_output(0, stdout, "");
            assert!(compare_case(&case("x"), &oak, &froe).is_err(), "{stdout:?}");
        }
        let oak = oak_rows(&["p"], &[&[None]]);
        let froe = froe_output(0, "p\n\n", "");
        assert!(compare_case(&case("x"), &oak, &froe).is_err());
    }

    #[test]
    fn an_exception_before_the_columns_leaves_standard_output_empty() {
        let oak = OakAnswer {
            failure: Some(failure(
                Stage::Execute,
                "javax.jcr.query.InvalidQueryException",
                "java.text.ParseException: Query: select * fr(*)o; expected: FROM",
            )),
            ..OakAnswer::default()
        };
        let stderr = "javax.jcr.query.InvalidQueryException: \
                      java.text.ParseException: Query: select * fr(*)o; expected: FROM\n";
        let same = froe_output(3, "", stderr);
        assert_eq!(compare_case(&case("select * fro"), &oak, &same), Ok(()));
        let succeeded = froe_output(0, "", "");
        assert!(compare_case(&case("select * fro"), &oak, &succeeded).is_err());
        let other_text = froe_output(3, "", "javax.jcr.query.InvalidQueryException: x\n");
        assert!(compare_case(&case("select * fro"), &oak, &other_text).is_err());
        let with_header = froe_output(3, "p\n", stderr);
        assert!(compare_case(&case("select * fro"), &oak, &with_header).is_err());
    }

    #[test]
    fn an_exception_while_iterating_follows_the_rows_before_it() {
        let mut oak = oak_rows(&["p"], &[&[Some("a")]]);
        oak.failure = Some(failure(
            Stage::Iterate,
            "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException",
            "The query read or traversed more than 1 nodes.",
        ));
        let stderr = "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException: \
                      The query read or traversed more than 1 nodes.\n";
        assert_eq!(
            compare_case(&case("x"), &oak, &froe_output(4, "p\na\n", stderr)),
            Ok(())
        );
        let report = compare_case(&case("x"), &oak, &froe_output(4, "p\n", stderr)).unwrap_err();
        assert!(report.contains("Oak returned 1 rows, froe 0"), "{report}");
    }

    #[test]
    fn unreadable_froe_output_is_a_difference() {
        let oak = oak_rows(&["p"], &[]);
        for froe in [
            froe_output(0, "p", ""),
            froe_output(0, "p\n", "warning\n"),
            froe_output(0, "p\n\\q\n", ""),
            FroeOutput {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
            },
        ] {
            assert!(compare_case(&case("x"), &oak, &froe).is_err(), "{froe:?}");
        }
        assert_eq!(
            compare_case(&case("x"), &oak, &froe_output(0, "p\n", "")),
            Ok(())
        );
    }

    #[test]
    fn the_command_line_carries_every_option() {
        let query = ProbeQuery::sql2("-x = $v")
            .in_language(Language::XPath)
            .window(Some(2), Some(1))
            .bind("v", "Long", "a:b=c");
        let arguments =
            froe_query_arguments(Path::new("/store"), Some(Path::new("/datastore")), &query);
        assert_eq!(
            arguments,
            [
                "query",
                "--format",
                "text",
                "--language",
                "xpath",
                "--limit",
                "2",
                "--offset",
                "1",
                "--bind",
                "v=Long:a:b=c",
                "--data-store",
                "/datastore",
                "--",
                "/store",
                "-x = $v",
            ]
        );
    }
}
