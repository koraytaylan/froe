//! `froe query`: the command line, the text and JSON sinks, the error
//! shapes and exit codes of SCOPE's command-line decision (plan 0013).
//!
//! The sinks and the bind parsing are included from the binary's source,
//! so synthetic results render exactly as the command renders real ones;
//! the command itself runs end to end over a store `froe::query::run`
//! answers. The store has no node-type registry, so a selector's type is
//! unknown to it, as Oak's parser reports.

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Output};

use froe::content::PropertyType;
use froe::content::value::BinaryValue;
use froe::java_number::BigDecimal;
use froe::query::model::values::{BinaryReference, PropertyValue, Value};
use froe::query::{ErrorPhase, QueryColumns, QueryError, QueryRow, RowSink};
use froe::writer::record_writer::ChildNodesToWrite;
use froe::writer::store_writer::WritableRepository;

mod support;

#[path = "../src/head.rs"]
#[allow(dead_code, reason = "query only uses the read-only head diagnostics")]
mod head;

#[path = "../src/query_output.rs"]
#[allow(
    dead_code,
    reason = "the command's sinks, included for their rendering"
)]
mod query_output;

#[path = "../src/query.rs"]
#[allow(
    dead_code,
    reason = "the command's bind parsing, included without its entry"
)]
mod query;

use query_output::{OutputFormat, OutputSink, SinkFailure};

fn froe_bin() -> &'static str {
    env!("CARGO_BIN_EXE_froe")
}

struct Store {
    path: std::path::PathBuf,
}

impl Store {
    /// A store whose head has `/content`.
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("froe-query-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create");
        let store = WritableRepository::open(&path).expect("open");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let content = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("content");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "content".to_owned(),
                    node: content,
                },
                &[],
            )
            .expect("root");
        let head = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".to_owned(),
                    node: root,
                },
                &[],
            )
            .expect("super root");
        writer.finish().expect("finish");
        let previous = store.head();
        assert!(store.compare_and_set_head(previous, head));
        store.close().expect("close");
        Self { path }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn froe_query(store: &Path, options: &[&str], statement: &str) -> Output {
    let mut command = Command::new(froe_bin());
    command.arg("query").args(options).arg("--");
    command.arg(store).arg(statement);
    command.output().expect("run froe query")
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).expect("UTF-8")
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "a row value is an Option; a null is written as None beside these"
)]
fn single(property_type: PropertyType, value: Value) -> Option<PropertyValue> {
    Some(PropertyValue::single(property_type, value))
}

fn columns(names: &[&str]) -> QueryColumns {
    QueryColumns {
        column_names: names.iter().map(|name| (*name).into()).collect(),
        selector_names: vec!["a".to_owned()],
        column_selector_names: vec!["a".to_owned()],
    }
}

/// A result through a sink, as the command prints it.
fn rendered(format: OutputFormat, columns: &QueryColumns, rows: &[QueryRow]) -> String {
    let mut sink = OutputSink::new(format, Vec::new(), None);
    sink.columns(columns).expect("columns");
    for row in rows {
        sink.row(row).expect("row");
    }
    let (output, failure) = sink.finish();
    assert!(failure.is_none());
    String::from_utf8(output).expect("UTF-8")
}

fn json_row(row: &QueryRow) -> String {
    let mut sink = OutputSink::new(OutputFormat::Json, Vec::new(), None);
    sink.row(row).expect("row");
    let (output, failure) = sink.finish();
    assert!(failure.is_none());
    text(&output).trim_end_matches('\n').to_owned()
}

/// One row of every value shape: each JCR type, a null and an array.
fn every_shape() -> (QueryColumns, QueryRow) {
    let row = QueryRow {
        path: Some("/a".to_owned()),
        values: vec![
            single(PropertyType::String, Value::String("/a".into())),
            None,
            single(PropertyType::Long, Value::Long(-42)),
            single(PropertyType::Double, Value::Double(1.0E-4)),
            single(PropertyType::Double, Value::Double(f64::NAN)),
            single(
                PropertyType::Decimal,
                Value::Decimal(BigDecimal::parse("1.50").expect("decimal")),
            ),
            single(PropertyType::Boolean, Value::Boolean(true)),
            single(
                PropertyType::Date,
                Value::Date("2024-01-02T03:04:05.006Z".to_owned()),
            ),
            single(PropertyType::Name, Value::String("nt:base".into())),
            single(
                PropertyType::Binary,
                Value::Binary(BinaryReference::Bytes(b"bin\xff".to_vec())),
            ),
            Some(PropertyValue::array(
                PropertyType::Long,
                vec![Value::Long(1), Value::Long(2)],
            )),
            Some(PropertyValue::array(PropertyType::String, Vec::new())),
        ],
    };
    let names = [
        "jcr:path", "null", "long", "double", "nan", "decimal", "boolean", "date", "name",
        "binary", "multi", "empty",
    ];
    (columns(&names), row)
}

// SCOPE: tab-separated values, a null as `\N`, a multi-valued value joined
// with a space as `Row.getValues` joins it (QL §12.9), each value as
// `Value.getString()` returns it (`Double.toString`, `BigDecimal.toString`,
// a binary decoded as UTF-8 with replacement).
#[test]
fn text_output_prints_the_columns_then_each_value_as_jcr_get_string() {
    let (columns, row) = every_shape();
    assert_eq!(
        rendered(OutputFormat::Text, &columns, &[row]),
        "jcr:path\tnull\tlong\tdouble\tnan\tdecimal\tboolean\tdate\tname\tbinary\tmulti\tempty\n\
         /a\t\\N\t-42\t1.0E-4\tNaN\t1.50\ttrue\t2024-01-02T03:04:05.006Z\tnt:base\tbin\u{fffd}\t1 2\t\n"
    );
}

// SCOPE: one object per line, typed values and real nulls; an array is
// the joined `STRING` JCR returns for it.
#[test]
fn json_output_prints_typed_values_and_real_nulls() {
    let (columns, row) = every_shape();
    let output = rendered(OutputFormat::Json, &columns, &[row]);
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(
        lines[0],
        r#"{"columns":["jcr:path","null","long","double","nan","decimal","boolean","date","name","binary","multi","empty"]}"#
    );
    assert_eq!(
        lines[1],
        concat!(
            r#"{"values":[{"type":"String","value":"/a"},null,{"type":"Long","value":-42},"#,
            r#"{"type":"Double","value":1.0E-4},{"type":"Double","value":"NaN"},"#,
            r#"{"type":"Decimal","value":"1.50"},{"type":"Boolean","value":true},"#,
            r#"{"type":"Date","value":"2024-01-02T03:04:05.006Z"},{"type":"Name","value":"nt:base"},"#,
            r#"{"type":"Binary","value":{"base64":"Ymlu/w=="}},{"type":"String","value":"1 2"},"#,
            r#"{"type":"String","value":""}]}"#
        )
    );
    assert_eq!(lines.len(), 2);
}

// SCOPE's escaping and terminal sanitizing: `\\`, `\t`, `\n`, `\r`, any
// other control or bidirectional formatting character as `\uXXXX`, so a
// literal `\N` stays distinct from a null.
#[test]
fn text_fields_are_escaped_and_sanitized() {
    let row = QueryRow {
        path: None,
        values: vec![
            single(
                PropertyType::String,
                Value::String("a\tb\nc\\d\re\u{1b}[31m\u{202e}f".into()),
            ),
            single(PropertyType::String, Value::String("\\N".into())),
        ],
    };
    assert_eq!(
        rendered(
            OutputFormat::Text,
            &columns(&["x\ty", "z"]),
            std::slice::from_ref(&row)
        ),
        "x\\ty\tz\na\\tb\\nc\\\\d\\re\\u001B[31m\\u202Ef\t\\\\N\n"
    );
    assert_eq!(
        json_row(&row),
        r#"{"values":[{"type":"String","value":"a\tb\nc\\d\re\u001b[31m\u202ef"},{"type":"String","value":"\\N"}]}"#
    );
}

// Plan 0013, the UTF-16 follow-up: a value holding an unpaired surrogate
// prints as the image's UTF-8 encoder writes it, `?` for each lone half and
// a pair as its code point (`q13-utf8-lone-surrogates/utf8-encode.tsv`,
// case `line/22`: `<strong>ab\uD835</strong>\uDC00 cd`), in both formats.
#[test]
fn unpaired_surrogates_print_as_the_image_prints_them() {
    let mut units: Vec<u16> = "<strong>ab".encode_utf16().collect();
    units.push(0xD835);
    units.extend("</strong>".encode_utf16());
    units.push(0xDC00);
    units.extend(" cd \u{1F600}".encode_utf16());
    let row = QueryRow {
        path: None,
        values: vec![single(
            PropertyType::String,
            Value::String(froe::java_text::JavaText::from_units(&units)),
        )],
    };
    assert_eq!(
        rendered(
            OutputFormat::Text,
            &columns(&["x"]),
            std::slice::from_ref(&row)
        ),
        "x\n<strong>ab?</strong>? cd \u{1F600}\n"
    );
    assert_eq!(
        json_row(&row),
        r#"{"values":[{"type":"String","value":"<strong>ab?</strong>? cd 😀"}]}"#
    );
}

// Plan 0013 task 1315: for `EXPLAIN`, JCR's `getColumnNames()` names the
// explained query's columns while the row's values are the plan and the
// statement. The sink prints what it is given and never pairs them up.
#[test]
fn explain_prints_the_columns_and_values_it_is_given() {
    let row = QueryRow {
        path: None,
        values: vec![
            single(
                PropertyType::String,
                Value::String(
                    "[nt:base] as [a] /* traverse\n    allNodes (warning: slow)\n */".into(),
                ),
            ),
            single(
                PropertyType::String,
                Value::String("select [jcr:path] from [nt:base] as [a]".into()),
            ),
        ],
    };
    assert_eq!(
        rendered(OutputFormat::Text, &columns(&["jcr:path"]), &[row]),
        "jcr:path\n[nt:base] as [a] /* traverse\\n    allNodes (warning: slow)\\n */\t\
         select [jcr:path] from [nt:base] as [a]\n"
    );
    assert_eq!(
        rendered(OutputFormat::Text, &columns(&[]), &[]),
        "\n",
        "a result with no columns still prints its (empty) column line"
    );
}

#[test]
fn binary_arrays_decode_each_member_independently_before_joining_and_escaping() {
    let mut bytes = vec![b'a'; 8191];
    bytes.extend([0xed, 0xa0, 0x80, b'\t', b'"', 0x1b]);
    bytes.extend(vec![b'b'; 65536]);
    // EOF replaces the incomplete prefix. The next element starts afresh.
    bytes.extend([0xf0, 0x90]);
    let row = QueryRow {
        path: None,
        values: vec![Some(PropertyValue::array(
            PropertyType::Binary,
            vec![
                Value::Binary(BinaryReference::Bytes(bytes)),
                Value::Binary(BinaryReference::Created(vec![0x80, 0x80])),
                Value::Binary(BinaryReference::Created(Vec::new())),
            ],
        ))],
    };
    let first = "a".repeat(8191);
    let second = "b".repeat(65536);
    assert_eq!(
        rendered(
            OutputFormat::Text,
            &columns(&["x"]),
            std::slice::from_ref(&row)
        ),
        format!("x\n{first}�\\t\"\\u001B{second}� �� \n")
    );
    assert_eq!(
        json_row(&row),
        format!(r#"{{"values":[{{"type":"String","value":"{first}�\t\"\u001b{second}� �� "}}]}}"#)
    );
}

#[test]
fn a_row_limit_failure_keeps_prior_rows_and_stops_the_sink() {
    let previous = QueryRow {
        path: None,
        values: vec![None],
    };
    let row = QueryRow {
        path: None,
        values: vec![single(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Created(vec![0; 100_000])),
        )],
    };
    for format in [OutputFormat::Text, OutputFormat::Json] {
        let mut sink = OutputSink::new(format, Vec::new(), None).with_max_row_bytes(Some(100_000));
        sink.row(&previous).expect("first row");
        assert!(sink.row(&row).is_err());
        assert!(sink.row(&previous).is_err());
        let (output, failure) = sink.finish();
        assert!(matches!(failure, Some(SinkFailure::Output(_))));
        assert_eq!(
            text(&output),
            match format {
                OutputFormat::Text => "\\N\n",
                OutputFormat::Json => "{\"values\":[null]}\n",
            }
        );
    }
}

/// A writer that accepts `budget` bytes, then fails.
struct FailingWriter {
    budget: usize,
    kind: io::ErrorKind,
}

impl Write for FailingWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.budget < buffer.len() {
            return Err(io::Error::from(self.kind));
        }
        self.budget -= buffer.len();
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// The open question of plan 0013 (a `RowSink` I/O error has no path back
// through `run`): the sink keeps the failure and returns an error so `run`
// stops; the command reports the kept failure, whatever `run` returns.
#[test]
fn a_failed_write_stops_the_sink_and_is_kept_for_the_command() {
    let mut sink = OutputSink::new(
        OutputFormat::Text,
        FailingWriter {
            budget: 4,
            kind: io::ErrorKind::BrokenPipe,
        },
        None,
    );
    sink.columns(&columns(&["abc"]))
        .expect("the column line fits");
    let row = QueryRow {
        path: None,
        values: vec![single(PropertyType::Long, Value::Long(1))],
    };
    assert!(sink.row(&row).is_err());
    assert!(
        sink.row(&row).is_err(),
        "a failed sink refuses every later row"
    );
    let (_, failure) = sink.finish();
    assert!(
        matches!(failure, Some(SinkFailure::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe)
    );
}

// A binary held outside the segment store: `getString()` throws what the
// image's `SegmentReader.readString` throws over its record (probe
// follow-up 2); its stream with no FileDataStore named is refused by rule.
#[test]
fn an_external_binary_value_reads_as_the_image_reads_it() {
    let row = QueryRow {
        path: None,
        values: vec![single(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Stored(BinaryValue::External {
                blob_identifier:
                    "024a11bc12d8709eed579a08725b40e62e958c70c085f7948132ca93df5760a8#20000"
                        .to_owned(),
            })),
        )],
    };
    let failure = |format| {
        let mut sink = OutputSink::new(format, Vec::new(), None);
        assert!(sink.row(&row).is_err());
        let (output, failure) = sink.finish();
        assert_eq!(output, b"");
        let Some(SinkFailure::Value(failure)) = failure else {
            panic!("expected a value failure, got {failure:?}");
        };
        failure.to_string()
    };
    assert_eq!(
        failure(OutputFormat::Text),
        "java.lang.IllegalStateException: String is too long: 2325599249768739249; possibly \
         trying to read a BLOB using getString; can not convert BLOB to String"
    );
    let refused = failure(OutputFormat::Json);
    assert!(
        refused.starts_with("R-query-external-blob: the binary 024a11bc"),
        "{refused}"
    );
}

// The JCR caller's exception text (QL §1.3) on standard error, tabs and
// line breaks kept, other controls escaped.
#[test]
fn exceptions_print_as_the_jcr_caller_sees_them() {
    let parse = QueryError {
        java_class: "java.text.ParseException".to_owned(),
        message: "Query:\nselect * fro(*)\u{1b}; expected: FROM".into(),
        phase: ErrorPhase::BeforeRows,
        cause: None,
        refusal: None,
        null_message: false,
    };
    assert_eq!(
        query_output::sanitize_exception_text(&parse.to_string()),
        "javax.jcr.query.InvalidQueryException: java.text.ParseException: Query:\n\
         select * fro(*)\\u001B; expected: FROM"
    );
}

// `NAME=VALUE` is a String; `NAME=TYPE:VALUE` takes the JCR type name
// exactly; the interop comparison's `v=Long:a:b=c` splits at the first
// `=` and the first `:`.
#[test]
fn bind_arguments_carry_an_optional_jcr_type() {
    let parsed = |argument| query::parse_bind_argument(argument).expect("bind");
    let bind = parsed("v=Long:a:b=c");
    assert_eq!(
        (bind.name.as_str(), bind.property_type, bind.text.as_str()),
        ("v", PropertyType::Long, "a:b=c")
    );
    let bind = parsed("p=nt:base");
    assert_eq!(
        (bind.property_type, bind.text.as_str()),
        (PropertyType::String, "nt:base")
    );
    let bind = parsed("p=String:Long:5");
    assert_eq!(
        (bind.property_type, bind.text.as_str()),
        (PropertyType::String, "Long:5")
    );
    let bind = parsed("u=URI:http://x");
    assert_eq!(
        (bind.property_type, bind.text.as_str()),
        (PropertyType::Uri, "http://x")
    );
    assert_eq!(parsed("e=").text, "");
    assert!(query::parse_bind_argument("novalue").is_err());
    assert!(query::parse_bind_argument("=x").is_err());
    let store = Store::new("bind-values");
    let repository = froe::store::Repository::open(&store.path).expect("open");
    let factory =
        froe::query::value_factory::ValueFactory::new(&repository.head()).expect("factory");
    let value = |argument| query::bind_value(&factory, &parsed(argument));
    assert_eq!(
        value("n=Long:7").expect("long"),
        PropertyValue::single(PropertyType::Long, Value::Long(7))
    );
    assert_eq!(
        value("b=Boolean:TRUE").expect("boolean"),
        PropertyValue::single(PropertyType::Boolean, Value::Boolean(true))
    );
    assert_eq!(
        value("b=Boolean:yes").expect("boolean"),
        PropertyValue::single(PropertyType::Boolean, Value::Boolean(false))
    );
    assert_eq!(
        value("x=Binary:hi").expect("binary"),
        PropertyValue::single(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Bytes(b"hi".to_vec()))
        )
    );
}

/// What Oak's parser says of `[nt:base]` in a store without a registry.
const UNKNOWN_NT_BASE: &str = "javax.jcr.query.InvalidQueryException: java.text.ParseException: \
                               Query: select [jcr:path] from [nt:base(*)]; expected: unknown node \
                               type\n";

// A run creates no file and writes no byte, and it answers while a writer
// holds the repository lock, so it takes none.
#[test]
fn a_query_creates_no_file_and_takes_no_lock() {
    let store = Store::new("read-only");
    let before = support::filesystem_snapshot::directory_snapshot(&store.path);
    for format in ["text", "json"] {
        let output = froe_query(
            &store.path,
            &["--format", format],
            "select [jcr:path] from [nt:base]",
        );
        assert_eq!(output.status.code(), Some(3), "{output:?}");
        assert_eq!(text(&output.stderr), UNKNOWN_NT_BASE);
    }
    assert_eq!(
        support::filesystem_snapshot::directory_snapshot(&store.path),
        before
    );
    let writer = WritableRepository::open(&store.path).expect("the writer takes the lock");
    let output = froe_query(&store.path, &[], "select [jcr:path] from [nt:base]");
    assert_eq!(
        output.status.code(),
        Some(3),
        "a query under a held lock still reaches the engine: {output:?}"
    );
    assert_eq!(text(&output.stderr), UNKNOWN_NT_BASE);
    writer.close().expect("close");
}

// The interop comparison's full argument shape parses (`--format`,
// `--language`, `--limit`, `--offset`, typed `--bind`, `--data-store`,
// `--` before the store and a statement starting `-`) and reaches the
// engine: the bind's `bindValue` parses the statement first, whose
// `ParseException` is one line on standard error, nothing on standard
// output, the exception's exit code.
#[test]
fn the_full_argument_shape_reaches_the_engine() {
    let store = Store::new("argument-shape");
    let data_store = store.path.join("no-such-data-store");
    let output = froe_query(
        &store.path,
        &[
            "--format",
            "text",
            "--language",
            "xpath",
            "--limit",
            "2",
            "--offset",
            "1",
            "--bind",
            "v=Long:5",
            "--data-store",
            data_store.to_str().expect("UTF-8"),
        ],
        "-x = $v",
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert_eq!(text(&output.stdout), "");
    assert_eq!(
        text(&output.stderr),
        "javax.jcr.query.InvalidQueryException: java.text.ParseException: Query:\n\
         -(*)x = $v; expected: /, *, @, (, .\n"
    );
}

// QL §1.3: `Query.setLimit`/`setOffset` throw `IllegalArgumentException`
// to the caller directly, unmapped; `ValueFactory.createValue` throws
// `ValueFormatException`. Each is one line with the exception exit code.
#[test]
fn caller_exceptions_print_with_the_exception_exit_code() {
    let store = Store::new("caller");
    for (options, expected) in [
        (
            vec!["--limit", "-1"],
            "java.lang.IllegalArgumentException: Limit may not be negative, is: -1\n",
        ),
        (
            vec!["--offset", "-3"],
            "java.lang.IllegalArgumentException: Offset may not be negative, is: -3\n",
        ),
        (
            vec!["--bind", "v=Long:x"],
            "javax.jcr.ValueFormatException: Invalid value x for type Long\n",
        ),
        (
            vec!["--bind", "v=Double:1.2.3"],
            "javax.jcr.ValueFormatException: Invalid value 1.2.3 for type Double\n",
        ),
        (
            vec!["--bind", "v=Decimal:e"],
            "javax.jcr.ValueFormatException: Invalid value e for type Decimal\n",
        ),
        (
            vec!["--bind", "v=Date:yesterday"],
            "javax.jcr.ValueFormatException: Invalid date yesterday\n",
        ),
        // Every value is created before the first `bindValue` (review
        // finding F8, task 1375): the malformed second value fails before
        // the first binding's unknown name could.
        (
            vec!["--bind", "bogus=1", "--bind", "v=Long:x"],
            "javax.jcr.ValueFormatException: Invalid value x for type Long\n",
        ),
    ] {
        let output = froe_query(&store.path, &options, "select * from [nt:base]");
        assert_eq!(output.status.code(), Some(3), "{options:?}: {output:?}");
        assert_eq!(text(&output.stdout), "", "{options:?}");
        assert_eq!(text(&output.stderr), expected, "{options:?}");
    }
}

// A malformed command line is a usage error (2); a store that will not
// open is froe's own failure (1). Neither prints to standard output.
#[test]
fn usage_and_store_failures_keep_their_exit_codes() {
    let store = Store::new("usage");
    let output = froe_query(
        &store.path,
        &["--bind", "nameless"],
        "select * from [nt:base]",
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(text(&output.stderr).contains("--bind expects NAME=VALUE"));
    assert_eq!(text(&output.stdout), "");
    let output = froe_query(&store.path, &["--language", "jql"], "x");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let missing = store.path.join("missing");
    let output = froe_query(&missing, &[], "select * from [nt:base]");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(text(&output.stdout), "");
    assert!(
        !missing.exists(),
        "opening a missing store must not create it"
    );
}
