//! compatVersion 1's row columns and a skip-tokenization restriction,
//! end to end, against the image: plan 0013's fixes for task 1375's second
//! frozen review (C1, C2, C3).
//!
//! The oracle is `tests/fixtures/query-lucene-review/` (`ReviewProbe.java`,
//! `run.sh MODE`): a JCR repository of the pinned image with only an
//! old-format compatVersion 1 definition over the content of
//! [`version_one_only`] (`out/v1old.tsv`), the same definition with
//! `includePropertyTypes` `[String]` (`out/v1types.tsv`), and one with
//! rules over an extracted binary (`out/v1.tsv`).
//!
//! * C1. `LucenePathCursor` answers `rep:excerpt` with
//!   `PropertyValues.newString(excerpt)`, and `excerpt` is computed only
//!   when the filter's `rep:excerpt` restriction is IS NOT NULL. A selected
//!   `rep:excerpt` column restricts it to EQUAL (`SelectorImpl.createFilter`),
//!   which wins over a condition's IS NOT NULL, so reading it throws the
//!   message-less `NullPointerException` (`c1/column`,
//!   `c1/column-and-not-null`); so does a LIKE condition, whose restriction
//!   wins too (`c1/condition-like`). Only an IS NOT NULL condition on its
//!   own (or a `<>`, which adds a second restriction that does not win)
//!   computes one, and its value is only tested for existence: a V1
//!   excerpt — the extracted binary's text, the one `:fulltext` a V1
//!   definition stores, or `""` — never reaches a row's value
//!   (`v1/condition-not-null`). `rep:excerpt(…)` is not the column the
//!   cursor answers, so it reads as null (`c1/column-function`).
//!   `AggregationCursor`'s rows read the current row's columns, so an
//!   aggregated row throws too (`c1/column-aggregated`).
//! * C2. A hit's `suggestWords` is `Collections.emptySet()`, so
//!   `rep:spellcheck()` and `rep:suggest()` read `[]` (`c2/*`).
//! * C3. A skip-tokenization property (`jcr:uuid`) restricted by an upper
//!   bound alone reads `pr.first.getValue(STRING)` of a `null`: the
//!   image's helpful `NullPointerException`, in the plan text and in the
//!   query (`c3/upper*`).

use std::fmt::Write as _;

use super::AggregateLuceneIndex;
use super::request::NULL_FIRST_TEXT;
use super::tests::{add, commit, context, filter, plan_of, version_one_only};
use crate::content::property::PropertyType as ContentType;
use crate::query::model::index_api::QueryIndex;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyValue, Value};
use crate::query::{QueryColumns, QueryError, QueryRow, RowSink};
use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, disk_store, standard_types};
use crate::writer::content_edit::operation_tests::Scratch;

/// The rows `query::run` delivers, each as its path and its columns but
/// `jcr:path`, as the probe prints them.
#[derive(Default)]
struct Rows {
    columns: Vec<String>,
    rows: Vec<String>,
}

/// A value as `Value.getString()` prints the probe's columns.
fn text(value: Option<&PropertyValue>) -> String {
    match value.map(|value| value.values.as_slice()) {
        None => "null".to_owned(),
        Some([Value::String(text)]) => text.printed().into_owned(),
        Some(other) => format!("{other:?}"),
    }
}

impl RowSink for Rows {
    fn columns(&mut self, columns: &QueryColumns) -> std::io::Result<()> {
        self.columns = columns
            .column_names
            .iter()
            .map(|name| name.lossy().to_owned())
            .collect();
        Ok(())
    }

    fn row(&mut self, row: &QueryRow) -> std::io::Result<()> {
        let mut line = row.path.clone().unwrap_or_default();
        for (column, value) in self.columns.iter().zip(&row.values) {
            if column != "jcr:path" {
                let _ = write!(line, " {column}={}", text(value.as_ref()));
            }
        }
        self.rows.push(line);
        Ok(())
    }
}

/// The rows `statement` (SQL-2) gives over `repository` before its
/// outcome.
fn run(repository: &Repository, statement: &str) -> (Vec<String>, Result<(), QueryError>) {
    let request = crate::query::QueryRequest {
        statement: statement.to_owned(),
        language: crate::query::Language::Sql2,
        no_literals: false,
        limit: None,
        offset: None,
        bindings: Vec::new(),
        data_store: None,
    };
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(crate::query::STACK_SIZE)
            .spawn_scoped(scope, || {
                let mut rows = Rows::default();
                let outcome =
                    crate::query::run(repository, &repository.head(), &request, &mut rows)
                        .map(|_| ());
                (rows.rows, outcome)
            })
            .expect("the query thread starts")
            .join()
            .expect("no panic")
    })
}

/// The `NullPointerException` the query raised.
fn null_pointer(outcome: Result<(), QueryError>) -> QueryError {
    let error = outcome.expect_err("Oak throws");
    assert_eq!(error.java_class, "java.lang.NullPointerException");
    error
}

const HELLO: &str = " FROM [nt:base] AS s WHERE CONTAINS(s.*, 'hello')";
const ZEBRA: &str = " FROM [nt:base] AS s WHERE CONTAINS(s.*, 'zebra')";

// C1 (`out/v1old.tsv`, `c1/*`).
#[test]
fn a_hit_s_excerpt_is_null_unless_is_not_null_is_the_restriction() {
    let scratch = version_one_only();
    let repository = Repository::open(&scratch.0).expect("the store");
    for statement in [
        format!("SELECT [jcr:path], [rep:excerpt]{HELLO}"),
        format!("SELECT [jcr:path], [rep:excerpt]{ZEBRA}"),
        format!("SELECT [jcr:path], [rep:excerpt]{HELLO} AND s.[rep:excerpt] IS NOT NULL"),
        format!("SELECT [jcr:path]{HELLO} AND s.[rep:excerpt] LIKE '%'"),
    ] {
        let (rows, outcome) = run(&repository, &statement);
        assert!(rows.is_empty(), "{statement}: {rows:?}");
        // `newString(null)`: `requireNonNull`'s message is `null`.
        assert_eq!(null_pointer(outcome).message, "", "{statement}");
    }
    let (rows, outcome) = run(
        &repository,
        &format!("SELECT [jcr:path], [rep:excerpt(text)]{HELLO}"),
    );
    outcome.expect("rows");
    assert_eq!(rows, ["/content/v/z1 rep:excerpt(text)=null"]);
    for condition in ["s.[rep:excerpt] IS NOT NULL", "s.[rep:excerpt] <> 'x'"] {
        let (rows, outcome) = run(
            &repository,
            &format!("SELECT [jcr:path]{HELLO} AND {condition}"),
        );
        outcome.expect("rows");
        assert_eq!(rows, ["/content/v/z1"], "{condition}");
    }
    let (mut rows, outcome) = run(
        &repository,
        &format!("SELECT [jcr:path]{ZEBRA} AND s.[rep:excerpt] IS NOT NULL"),
    );
    outcome.expect("rows");
    rows.sort();
    assert_eq!(
        rows,
        [
            "/content/v/file",
            "/content/v/file/jcr:content",
            "/content/v/z1",
            "/content/v/z2",
            "/content/v/z3"
        ]
    );
}

// C1 and C2 on the cursor's own rows: an aggregated row reads the
// columns of the row it aggregates, the throwing excerpt included.
#[test]
fn every_row_of_the_cursor_answers_the_hit_s_columns() {
    let scratch = version_one_only();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let zebra = filter(None, "zebra");
    let plan = plan_of(&cx, &zebra);
    let index = AggregateLuceneIndex::new(NO_STORE);
    let mut cursor = index.query(&plan, &cx).expect("a cursor");
    let mut paths = Vec::new();
    while let Some(row) = cursor.next_row().expect("a row") {
        let error = row.column("rep:excerpt").expect_err("newString(null)");
        assert_eq!(error.java_class, "java.lang.NullPointerException");
        assert_eq!(error.message, "");
        for column in ["rep:spellcheck()", "rep:suggest()"] {
            assert_eq!(text(row.column(column).expect("a value")), "[]");
        }
        assert_eq!(text(row.column("rep:excerpt(text)").expect("null")), "null");
        paths.push(row.path);
    }
    assert!(
        paths.iter().any(|path| path == "/content/v/file"),
        "{paths:?}"
    );
}

// C2 (`out/v1old.tsv`, `c2/*`).
#[test]
fn a_hit_s_suggestions_are_the_empty_set() {
    let scratch = version_one_only();
    let repository = Repository::open(&scratch.0).expect("the store");
    let (rows, outcome) = run(
        &repository,
        &format!("SELECT [jcr:path], [rep:spellcheck()], [rep:suggest()]{HELLO}"),
    );
    outcome.expect("rows");
    assert_eq!(rows, ["/content/v/z1 rep:spellcheck()=[] rep:suggest()=[]"]);
}

/// [`version_one_only`]'s definition, with `includePropertyTypes`
/// `[String]` (without it, `all` is -1, which includes no type), over
/// `z1` alone.
fn string_types() -> Scratch {
    let scratch = Scratch::new("lucene-compat-string-types");
    let old = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "1")
        .multiple("includePropertyTypes", ContentType::String, &["String"])
        .boolean("reindex", true);
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured").child("old", old),
            ),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    let lines = vec![
        add("/content/v", "nt:unstructured", None),
        add("/content/v/z1", "nt:unstructured", Some("zebra hello")),
    ];
    commit(&scratch, &lines);
    scratch
}

// C3 (`out/v1types.tsv`, `c3/*`).
#[test]
fn a_skip_tokenization_property_with_only_an_upper_bound_throws_oak_s_text() {
    let scratch = string_types();
    let repository = Repository::open(&scratch.0).expect("the store");
    for operator in ["<", "<="] {
        for explain in ["", "EXPLAIN "] {
            let statement =
                format!("{explain}SELECT [jcr:path]{HELLO} AND s.[jcr:uuid] {operator} 'z'");
            let (rows, outcome) = run(&repository, &statement);
            assert!(rows.is_empty(), "{statement}: {rows:?}");
            assert_eq!(
                null_pointer(outcome).message,
                NULL_FIRST_TEXT,
                "{statement}"
            );
        }
    }
    assert_eq!(
        NULL_FIRST_TEXT,
        "Cannot invoke \"org.apache.jackrabbit.oak.api.PropertyValue.getValue(\
         org.apache.jackrabbit.oak.api.Type)\" because \"pr.first\" is null"
    );
    let (plan, outcome) = run(
        &repository,
        &format!("EXPLAIN SELECT [jcr:path]{HELLO} AND s.[jcr:uuid] > 'a'"),
    );
    outcome.expect("a plan");
    assert_eq!(plan.len(), 1);
    let (plan, outcome) = run(
        &repository,
        &format!("EXPLAIN SELECT [jcr:path]{HELLO} AND s.[text] < 'z'"),
    );
    outcome.expect("a plan");
    assert_eq!(plan.len(), 1);
}
