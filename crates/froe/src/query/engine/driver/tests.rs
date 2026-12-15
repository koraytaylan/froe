//! End to end over fixture stores: QL §14's store S1 and the cases that
//! need no Lucene index, run as the JCR caller runs them.

use std::collections::BTreeSet;

use crate::content::NodeState;
use crate::content::property::PropertyType;
use crate::query::engine::evaluate::StoreBinaries;
use crate::query::indexes::node_type::NodeTypeIndex;
use crate::query::indexes::node_type::reference::ReferenceIndex;
use crate::query::indexes::property::plan::PropertyIndex;
use crate::query::indexes::type_registry::TypeRegistry;
use crate::query::model::index_api::{QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::compare::internal_string;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyValue, Value};
use crate::query::{
    ErrorPhase, Language, QueryColumns, QueryError, QueryOutcome, QueryRequest, QueryRow, RowSink,
};
use crate::writer::content_edit::fixture::{Node, standard_types, store};

use super::execute;

mod deep;
mod names;
mod null_type;
mod offered;
mod prepare_budget;
mod qe;
mod qe_joins;
mod qe_results;
mod ql;
mod utf16;
mod values;

/// What the sink received.
#[derive(Default)]
struct Collected {
    columns: Option<QueryColumns>,
    rows: Vec<QueryRow>,
    /// The columns each row's `getValue` is asked for.
    probe: Vec<String>,
    /// Their answers, per row: the value's text or the error's.
    probed: Vec<Vec<String>>,
}

impl RowSink for Collected {
    fn row_with_values(
        &mut self,
        row: &QueryRow,
        values: &dyn crate::query::RowValues,
    ) -> std::io::Result<()> {
        let answers = self
            .probe
            .iter()
            .map(|column| match values.value(column) {
                Ok(value) => text(value.as_ref()),
                Err(error) => error.to_string(),
            })
            .collect();
        self.probed.push(answers);
        self.row(row)
    }

    fn columns(&mut self, columns: &QueryColumns) -> std::io::Result<()> {
        self.columns = Some(columns.clone());
        Ok(())
    }

    fn row(&mut self, row: &QueryRow) -> std::io::Result<()> {
        self.rows.push(row.clone());
        Ok(())
    }
}

/// One run's outcome.
struct Run {
    collected: Collected,
    outcome: Result<QueryOutcome, QueryError>,
}

impl Run {
    fn paths(&self) -> Vec<String> {
        self.collected
            .rows
            .iter()
            .map(|row| row.path.clone().unwrap_or_else(|| "-".to_owned()))
            .collect()
    }

    fn path_set(&self) -> BTreeSet<String> {
        self.paths().into_iter().collect()
    }

    fn values(&self) -> Vec<Vec<String>> {
        self.collected
            .rows
            .iter()
            .map(|row| {
                row.values
                    .iter()
                    .map(|value| text(value.as_ref()))
                    .collect()
            })
            .collect()
    }

    fn error(&self) -> &QueryError {
        self.outcome.as_ref().expect_err("Oak throws")
    }

    fn ok(&self) -> u64 {
        match &self.outcome {
            Ok(outcome) => outcome.rows,
            Err(error) => panic!("Oak answers, froe threw {error}"),
        }
    }
}

fn text(value: Option<&PropertyValue>) -> String {
    match value {
        None => "null".to_owned(),
        Some(value) => internal_string(value, NO_STORE)
            .expect("readable")
            .into_lossy(),
    }
}

/// QL §14 store S1.
fn s1() -> Vec<(&'static str, Node)> {
    let unstructured = || Node::typed("nt:unstructured");
    let t = unstructured()
        .child(
            "a",
            unstructured()
                .string("p", "a")
                .prop("n", PropertyType::Long, "1")
                .prop("d", PropertyType::Date, "2020-01-01T00:00:00.000Z")
                .child("jcr:content", unstructured().string("title", "inner")),
        )
        .child(
            "b",
            unstructured()
                .string("p", "b")
                .prop("n", PropertyType::Long, "2")
                .multiple("tags", PropertyType::String, &["x", "y"]),
        )
        .child(
            "c",
            unstructured()
                .string("p", "c")
                .prop("n", PropertyType::Long, "10")
                .string("title", "Hello World"),
        )
        .child(
            "d",
            unstructured().multiple("p", PropertyType::String, &["a", "c"]),
        )
        .child("e", unstructured());
    let content = unstructured()
        .child("t", t)
        .child(
            "t2",
            unstructured().child("a", unstructured().string("p", "a")),
        )
        .child("f", Node::typed("sling:Folder"));
    vec![("content", content)]
}

fn request(statement: &str) -> QueryRequest {
    QueryRequest {
        statement: statement.to_owned(),
        language: Language::Sql2,
        no_literals: false,
        limit: None,
        offset: None,
        bindings: Vec::new(),
        data_store: None,
    }
}

/// Runs `work` on a thread of the stack `query::run` needs
/// ([`crate::query::STACK_SIZE`]), as `froe query` runs it.
fn on_query_thread<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("froe-query-test".to_owned())
            .stack_size(crate::query::STACK_SIZE)
            .spawn_scoped(scope, work)
            .expect("the query thread starts")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Runs `request` over a store of `content` with `settings`, offering the
/// property, node-type and reference indexes.
fn run_with(content: Vec<(&str, Node)>, request: &QueryRequest, settings: &Settings) -> Run {
    run_offering(content, request, settings, &[])
}

/// [`run_with`], offering `extra` indexes after the store's own.
fn run_offering(
    content: Vec<(&str, Node)>,
    request: &QueryRequest,
    settings: &Settings,
    extra: &[&(dyn QueryIndex + Sync)],
) -> Run {
    run_into(content, request, settings, extra, Collected::default())
}

/// [`run_offering`] into `collected`.
fn run_into(
    content: Vec<(&str, Node)>,
    request: &QueryRequest,
    settings: &Settings,
    extra: &[&(dyn QueryIndex + Sync)],
    mut collected: Collected,
) -> Run {
    on_query_thread(move || {
        let (segments, head) = store(&standard_types(), content);
        let super_root = NodeState::new(&segments, head);
        let root = super_root
            .child_node("root")
            .expect("readable")
            .expect("a root");
        let registry = TypeRegistry::new(&root).expect("a registry");
        let cx = QueryContext {
            provider: &segments,
            root,
            settings,
            node_types: &registry,
            data_store: None,
        };
        let binaries = StoreBinaries {
            provider: &segments,
        };
        let property = PropertyIndex::new(&binaries);
        let mut indexes: Vec<&dyn QueryIndex> = vec![&property, &NodeTypeIndex, &ReferenceIndex];
        indexes.extend(extra.iter().map(|index| *index as &dyn QueryIndex));
        let outcome = execute(&cx, &indexes, request, &mut collected);
        Run { collected, outcome }
    })
}

fn run(statement: &str) -> Run {
    run_with(s1(), &request(statement), &Settings::IMAGE)
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

// QL §14 #1: the descendants, with the wildcard columns of the type.
#[test]
fn descendants_are_selected_with_the_wildcard_columns() {
    let run = run("SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, '/content/t')");
    run.ok();
    assert_eq!(
        run.path_set(),
        set(&[
            "/content/t/a",
            "/content/t/a/jcr:content",
            "/content/t/b",
            "/content/t/c",
            "/content/t/d",
            "/content/t/e",
        ])
    );
    let columns = run.collected.columns.as_ref().expect("columns");
    assert_eq!(columns.selector_names, ["s"]);
    assert_eq!(columns.column_selector_names, ["s"]);
}

// QL §14 #2: a multi-valued property matches when one value does.
#[test]
fn an_equality_matches_a_multi_valued_property() {
    let run = run("SELECT [jcr:path], [p] FROM [nt:unstructured] WHERE [p] = 'a'");
    run.ok();
    assert_eq!(
        run.collected
            .columns
            .as_ref()
            .expect("columns")
            .column_names,
        ["jcr:path", "p"]
    );
    let mut values = run.values();
    values.sort();
    assert_eq!(
        values,
        [
            vec!["/content/t/a".to_owned(), "a".to_owned()],
            vec!["/content/t/d".to_owned(), "a,c".to_owned()],
            vec!["/content/t2/a".to_owned(), "a".to_owned()],
        ]
    );
}

// QL §14 #3: IN with a repeated value.
#[test]
fn an_in_list_selects_each_value_once() {
    let run = run(
        "SELECT * FROM [nt:unstructured] WHERE [p] IN('c', 'a', 'b', 'a') \
         AND ISDESCENDANTNODE('/content/t')",
    );
    run.ok();
    assert_eq!(
        run.path_set(),
        set(&[
            "/content/t/a",
            "/content/t/b",
            "/content/t/c",
            "/content/t/d"
        ])
    );
}

// QL §14 #4–#5, QE §2.5: without an index on either property the union
// alternative costs 10 more than two traversals, so the original query
// runs.
#[test]
fn an_or_without_indexes_keeps_the_original_query() {
    let run = run("SELECT * FROM [nt:unstructured] AS s WHERE s.[p] = 'a' OR s.[n] = 2");
    run.ok();
    assert_eq!(
        run.path_set(),
        set(&[
            "/content/t/a",
            "/content/t/b",
            "/content/t/d",
            "/content/t2/a"
        ])
    );
    let explain = run_with(
        s1(),
        &request("EXPLAIN SELECT * FROM [nt:unstructured] AS s WHERE s.[p] = 'a' OR s.[n] = 2"),
        &Settings::IMAGE,
    );
    explain.ok();
    let values = explain.values();
    assert_eq!(values.len(), 1);
    assert!(!values[0][0].contains(" union "), "{}", values[0][0]);
    assert!(values[0][0].starts_with("[nt:unstructured] as [s] /* traverse"));
    assert_eq!(
        values[0][1],
        "SELECT * FROM [nt:unstructured] AS s WHERE s.[p] = 'a' OR s.[n] = 2"
    );
    // The rows of EXPLAIN carry no path; the columns are the statement's.
    assert_eq!(explain.paths(), ["-"]);
}

// QE §7.5: a union gives the left side's rows, then the right side's not
// already given; its plan joins the sides' plans.
#[test]
fn a_union_gives_the_left_rows_first() {
    let statement = "SELECT * FROM [nt:unstructured] AS s WHERE s.[n] = 2 \
                     UNION SELECT * FROM [nt:unstructured] AS s WHERE s.[p] = 'a' OR s.[n] = 2";
    let rows = run(statement);
    rows.ok();
    let paths = rows.paths();
    assert_eq!(paths[0], "/content/t/b");
    assert_eq!(
        paths[1..].iter().cloned().collect::<BTreeSet<_>>(),
        set(&["/content/t/a", "/content/t/d", "/content/t2/a"])
    );
    let explain = run(&format!("EXPLAIN {statement}"));
    explain.ok();
    let values = explain.values();
    assert!(
        values[0][0].contains(" */ union [nt:unstructured] as [s]"),
        "{}",
        values[0][0]
    );
    // The left query keeps the whole statement it was parsed from.
    assert_eq!(values[0][1], statement);
}

// QL §14 #6–#7: nulls sort first ascending and last descending.
#[test]
fn nulls_sort_first_ascending_and_last_descending() {
    let ascending =
        run("SELECT * FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t') ORDER BY [n]");
    ascending.ok();
    let paths = ascending.paths();
    assert_eq!(paths.len(), 5);
    assert_eq!(
        paths[..2].iter().cloned().collect::<BTreeSet<_>>(),
        set(&["/content/t/d", "/content/t/e"])
    );
    assert_eq!(paths[2..], ["/content/t/a", "/content/t/b", "/content/t/c"]);
    let descending =
        run("SELECT * FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t') ORDER BY [n] DESC");
    descending.ok();
    let paths = descending.paths();
    assert_eq!(paths[..3], ["/content/t/c", "/content/t/b", "/content/t/a"]);
}

// QL §14 #8–#10: literals converted to the property's type.
#[test]
fn literals_compare_in_the_property_type() {
    let run = run("SELECT * FROM [nt:unstructured] WHERE [n] > 1.5");
    assert_eq!(run.path_set(), set(&["/content/t/b", "/content/t/c"]));
    let run = run_with(
        s1(),
        &request(
            "SELECT * FROM [nt:unstructured] WHERE [d] > CAST('2019-01-01T00:00:00.000Z' AS DATE)",
        ),
        &Settings::IMAGE,
    );
    assert_eq!(run.path_set(), set(&["/content/t/a"]));
}

// QL §14 #11: the cast fails before any row, as Oak's
// NumberFormatException that the JCR layer wraps.
#[test]
fn a_failing_cast_is_an_invalid_query() {
    let run = run("SELECT * FROM [nt:unstructured] WHERE [n] = CAST('x' AS LONG)");
    let error = run.error();
    assert_eq!(error.phase, ErrorPhase::BeforeRows);
    assert_eq!(
        error.to_string(),
        "javax.jcr.query.InvalidQueryException: java.lang.NumberFormatException: \
         For input string: \"x\""
    );
    assert!(run.collected.columns.is_none());
}

// QL §14 #12–#14: functions.
#[test]
fn functions_select_their_rows() {
    let run = run("SELECT * FROM [nt:unstructured] WHERE LOWER([title]) LIKE 'hello%'");
    assert_eq!(run.path_set(), set(&["/content/t/c"]));
    let run = run_with(
        s1(),
        &request(
            "SELECT * FROM [nt:unstructured] WHERE NAME() = 'a' AND ISDESCENDANTNODE('/content')",
        ),
        &Settings::IMAGE,
    );
    assert_eq!(run.path_set(), set(&["/content/t/a", "/content/t2/a"]));
    let run = run_with(
        s1(),
        &request("SELECT * FROM [nt:unstructured] WHERE NAME() = 'jcr:content'"),
        &Settings::IMAGE,
    );
    assert_eq!(run.path_set(), set(&["/content/t/a/jcr:content"]));
}

// QL §14 #15: LENGTH of a multi-valued property throws while iterating,
// after the rows before it.
#[test]
fn length_of_a_multi_valued_property_throws_while_iterating() {
    let run =
        run("SELECT * FROM [nt:unstructured] WHERE LENGTH([p]) = 1 AND ISCHILDNODE('/content/t')");
    let error = run.error();
    assert_eq!(error.phase, ErrorPhase::WhileIterating);
    assert_eq!(
        error.to_string(),
        "java.lang.IllegalArgumentException: LENGTH(x) on multi-valued property is not supported"
    );
    assert!(run.collected.columns.is_some());
}

// QL §14 #16–#17: relative properties and the inexistence check.
#[test]
fn relative_properties_and_is_null() {
    let run = run("SELECT * FROM [nt:unstructured] WHERE [jcr:content/title] = 'inner'");
    assert_eq!(run.path_set(), set(&["/content/t/a"]));
    let run = run_with(
        s1(),
        &request(
            "SELECT * FROM [nt:unstructured] WHERE [jcr:content/title] IS NULL \
             AND ISCHILDNODE('/content/t')",
        ),
        &Settings::IMAGE,
    );
    assert_eq!(
        run.path_set(),
        set(&[
            "/content/t/b",
            "/content/t/c",
            "/content/t/d",
            "/content/t/e"
        ])
    );
}

// QL §14 #18–#19: joins; the outer join keeps a left row with a null
// right side.
#[test]
fn inner_and_outer_joins() {
    let inner = run(
        "SELECT a.* FROM [nt:unstructured] AS a INNER JOIN [nt:unstructured] AS b \
         ON ISCHILDNODE(b, a) WHERE ISDESCENDANTNODE(a, '/content/t')",
    );
    inner.ok();
    assert_eq!(inner.path_set(), set(&["/content/t/a"]));
    let columns = inner.collected.columns.as_ref().expect("columns");
    assert_eq!(columns.selector_names, ["b", "a"]);
    let outer = run(
        "SELECT a.[jcr:path], b.[p] FROM [nt:unstructured] AS a LEFT OUTER JOIN \
         [nt:unstructured] AS b ON ISCHILDNODE(b, a) WHERE ISDESCENDANTNODE(a, '/content/t')",
    );
    outer.ok();
    let mut values = outer.values();
    values.sort();
    assert_eq!(values.len(), 6);
    assert!(values.contains(&vec!["/content/t/a".to_owned(), "null".to_owned()]));
    assert!(values.contains(&vec!["/content/t/e".to_owned(), "null".to_owned()]));
    // Two column selectors: the JCR row has no single path.
    assert!(outer.collected.rows.iter().all(|row| row.path.is_none()));
}

// QL §14 #22: OPTION(LIMIT, OFFSET).
#[test]
fn limit_and_offset_options_page_the_rows() {
    let all = run(
        "SELECT * FROM [nt:unstructured] WHERE ISDESCENDANTNODE('/content') ORDER BY [jcr:path]",
    );
    let paged = run(
        "SELECT * FROM [nt:unstructured] WHERE ISDESCENDANTNODE('/content') ORDER BY [jcr:path] \
         OPTION(LIMIT 2, OFFSET 1)",
    );
    assert_eq!(paged.paths(), all.paths()[1..3]);
    let mut given = request(
        "SELECT * FROM [nt:unstructured] WHERE ISDESCENDANTNODE('/content') ORDER BY [jcr:path]",
    );
    given.limit = Some(-1);
    let negative = run_with(s1(), &given, &Settings::IMAGE);
    assert_eq!(
        negative.error().to_string(),
        "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: \
         Value may not be negative, is: -1"
    );
}

// QL §14 #23, §13.2: a traversal refused by its option.
#[test]
fn a_traversal_is_refused_under_traversal_fail() {
    let run = run("SELECT * FROM [nt:unstructured] OPTION(TRAVERSAL FAIL)");
    assert_eq!(
        run.error().to_string(),
        "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: \
         Traversal query (query without index): SELECT * FROM [nt:unstructured] \
         OPTION(TRAVERSAL FAIL); called by (<function not configured>); consider creating an index"
    );
}

// QL §14 #25, QL §1.2 step 5: an init failure is wrapped with the
// statement.
#[test]
fn an_init_failure_is_wrapped_with_the_statement() {
    let statement = "SELECT * FROM [nt:base] AS a INNER JOIN [nt:base] AS a ON ISCHILDNODE(a, a)";
    let run = run(statement);
    let error = run.error();
    assert_eq!(error.java_class, "java.text.ParseException");
    assert!(
        error.message.lossy().starts_with(&format!("{statement}: ")),
        "{}",
        error.message.lossy()
    );
    assert_eq!(
        error.cause.as_ref().map(|cause| cause.java_class.as_str()),
        Some("java.lang.IllegalArgumentException")
    );
}

// QL §14 #27, QE §10.3: MEASURE reports the rows and each selector's
// scans, with the statement's column names.
#[test]
fn measure_counts_rows_and_scans() {
    let run =
        run("MEASURE SELECT * FROM [nt:unstructured] AS s WHERE ISCHILDNODE(s, '/content/t')");
    run.ok();
    let values = run.values();
    assert_eq!(values[0], ["query", "5"]);
    assert_eq!(values[1][0], "s");
    assert!(run.collected.rows.iter().all(|row| row.path.is_none()));
}

// QL §2: the length limit, checked before anything else.
#[test]
fn an_overlong_statement_is_refused_as_oak_refuses_it() {
    let settings = Settings::IMAGE;
    let statement = format!(
        "SELECT * FROM [nt:base] WHERE [x] = '{}'",
        "y".repeat(settings.query_length_error_limit)
    );
    let length = statement.encode_utf16().count();
    let run = run_with(s1(), &request(&statement), &settings);
    assert_eq!(
        run.error().to_string(),
        format!(
            "javax.jcr.query.InvalidQueryException: java.text.ParseException: Query length \
             {length} is larger than max supported query length: {}",
            settings.query_length_error_limit
        )
    );
}

// QL §13.1, QE §6.1: the read limit throws while iterating, after the
// rows the JCR caller saw: the cursor loses the row before its failing
// read, and the caller's look-ahead the one before that.
#[test]
fn the_read_limit_fires_after_the_same_rows() {
    let mut parent = Node::typed("nt:unstructured");
    for i in 0..2500 {
        parent = parent.child(&format!("n{i}"), Node::typed("nt:unstructured"));
    }
    let settings = Settings {
        limit_reads: 1200,
        ..Settings::IMAGE
    };
    let run = run_with(
        vec![("big", parent)],
        &request("SELECT * FROM [nt:base] WHERE ISCHILDNODE('/big') OPTION(TRAVERSAL OK)"),
        &settings,
    );
    let error = run.error();
    assert_eq!(error.phase, ErrorPhase::WhileIterating);
    assert_eq!(
        error.message,
        "The query read or traversed more than 1200 nodes. To avoid affecting other tasks, \
         processing was stopped."
    );
    // The 2000th read fails (the 1000th passed): the cursor returned
    // 1998 rows, the caller printed all but the last.
    assert_eq!(run.collected.rows.len(), 1997);
}

// QL §12.9: a row's values are the column values as Oak holds them;
// the CLI joins arrays.
#[test]
fn a_bind_variable_is_bound_to_every_query() {
    let mut bound = request("SELECT [p] FROM [nt:unstructured] WHERE [p] = $v OR [n] = $m");
    bound.bindings = vec![
        (
            "v".to_owned(),
            PropertyValue::single(PropertyType::String, Value::String("b".into())),
        ),
        (
            "m".to_owned(),
            PropertyValue::single(PropertyType::Long, Value::Long(10)),
        ),
    ];
    let answered = run_with(s1(), &bound, &Settings::IMAGE);
    answered.ok();
    assert_eq!(answered.path_set(), set(&["/content/t/b", "/content/t/c"]));
    let unbound = run("SELECT [p] FROM [nt:unstructured] WHERE [p] = $v");
    assert_eq!(
        unbound.error().to_string(),
        "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: \
         Bind variable value not set: v"
    );
}

// QL §7.10: an XPath statement runs through its converted SQL-2.
#[test]
fn an_xpath_statement_runs_converted() {
    let mut xpath = request("/jcr:root/content/t/*[@p = 'a']");
    xpath.language = Language::XPath;
    let run = run_with(s1(), &xpath, &Settings::IMAGE);
    run.ok();
    assert_eq!(run.path_set(), set(&["/content/t/a", "/content/t/d"]));
}

// QL §12.2: an unselected `jcr:path` and an unknown column.
#[test]
fn get_value_falls_back_to_the_path() {
    use super::columns::row_value;
    use crate::query::engine::results::{ResultRow, RowColumns};
    use std::rc::Rc;
    let row = ResultRow {
        columns: Rc::new(RowColumns {
            names: vec!["p".into()],
        }),
        paths: vec![Some("/content/t/a".to_owned())],
        values: vec![None],
        origins: vec![crate::query::model::values::conversion::Origin::Memory],
        distinct_values: Some(vec![true]),
        order_values: Vec::new(),
    };
    let (segments, head) = store(&standard_types(), s1());
    let root = NodeState::new(&segments, head)
        .child_node("root")
        .expect("readable")
        .expect("a root");
    let settings = Settings::IMAGE;
    let path = row_value(&row, "jcr:path", &root, None, &settings).expect("a path");
    assert_eq!(text(path.as_ref()), "/content/t/a");
    let missing = row_value(&row, "q", &root, None, &settings).expect_err("not found");
    assert_eq!(missing.message, "Column not found: q");
    let excerpt = row_value(&row, "rep:excerpt(.)", &root, None, &settings).expect("an excerpt");
    assert!(excerpt.is_some());
}

// QE §8.4 (1332, confirmed in the image by the probe follow-up): an inner
// join that only an outer join's right-hand side can link leaves no
// joinable source, and `QueryImpl.prepare` throws its NullPointerException
// at execute, before any row.
#[test]
fn an_inner_join_on_an_outer_side_throws_at_execute() {
    let run = run(
        "SELECT * FROM [nt:unstructured] AS a LEFT OUTER JOIN [nt:unstructured] AS b \
         ON ISCHILDNODE(b, a) INNER JOIN [nt:unstructured] AS c ON ISCHILDNODE(c, b)",
    );
    let error = run.error();
    assert_eq!(error.phase, ErrorPhase::BeforeRows);
    assert_eq!(
        error.to_string(),
        "java.lang.NullPointerException: Cannot invoke \"org.apache.jackrabbit.oak.query.ast.\
         SourceImpl.prepare(org.apache.jackrabbit.oak.query.plan.ExecutionPlan)\" because \
         \"best\" is null"
    );
    assert!(run.collected.columns.is_none());
}

// Review finding E1 (task 1375): `SameNodeJoinConditionImpl` has no
// `copyOf`, so the original and the `OR` to `UNION` copies share one
// `ISSAMENODE` condition, bound by the last `init` to a copy's selectors.
// The original plans the join without `KNOWN_PATH` and its first joined
// row reads a null `p1` (`query-review-1375/out/out.tsv`, `same-node-or`).
#[test]
fn an_issamenode_shared_with_union_copies_reads_null_paths() {
    let shared = "SELECT [a].[jcr:path] FROM [nt:base] AS a INNER JOIN [nt:base] AS b \
                  ON ISSAMENODE(a, b) WHERE a.[n] = 1 OR a.[p] = 'c'";
    let run_one = run(shared);
    let error = run_one.error();
    assert_eq!(error.java_class, "java.lang.NullPointerException");
    assert_eq!(
        error.message,
        "Cannot invoke \"String.equals(Object)\" because \"p1\" is null"
    );
    let explained = run(&format!("EXPLAIN {shared}"));
    explained.ok();
    let plan = explained.values()[0][0].clone();
    let sides: Vec<&str> = plan.split(" inner join ").collect();
    assert_eq!(sides.len(), 2, "{plan}");
    let a_plan = sides[0].trim_start_matches("[nt:base] as [a] ");
    let b_plan = sides[1].trim_start_matches("[nt:base] as [b] ");
    assert!(b_plan.starts_with(a_plan), "b restricted like a: {plan}");
    // With a path: its normal form, then `PathUtils.concat(null, …)`.
    let with_path = "SELECT [a].[jcr:path] FROM [nt:base] AS a INNER JOIN [nt:base] AS b \
                     ON ISSAMENODE(a, b, [jcr:content]) WHERE a.[n] = 1 OR a.[p] = 'c'";
    let error = run(with_path).error().clone();
    assert_eq!(error.java_class, "java.lang.NullPointerException");
    assert_eq!(
        error.message,
        "Cannot invoke \"String.isEmpty()\" because \"parentPath\" is null"
    );
    // Without an alternative the condition is the query's own.
    let alone = "SELECT [a].[jcr:path] FROM [nt:base] AS a INNER JOIN [nt:base] AS b \
                 ON ISSAMENODE(a, b) WHERE a.[n] = 1";
    let alone = run(alone);
    alone.ok();
    assert_eq!(alone.paths(), ["/content/t/a"]);
}
