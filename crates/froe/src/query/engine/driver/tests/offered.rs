//! End to end with test indexes offered beside the store's own: the
//! columns an index row computes only when read (the 1338 follow-up's
//! lazy `IndexRow` columns) and the tie-break between advanced plans of
//! equal cost whose name is `null` (a compatVersion 1 `LuceneIndex` plan).
//! Oak's texts were probed in the image (`tests/fixtures/query-engine/`).

use crate::query::indexes::lucene::cursor::{ExcerptMap, ResultRow, fail_virtual_row_columns};
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{
    Cursor, IndexPlan, IndexRow, OrderEntry, QueryContext, QueryIndex,
};
use crate::query::model::values::conversion::NULL_POINTER;
use crate::query::{ErrorPhase, QueryError};

use super::{request, run_offering, s1};
use crate::query::model::settings::Settings;

/// An advanced index answering every filter with one plan of cost
/// `1 + entries` named `plan_name`, whose cursor returns `rows`.
struct OfferedIndex {
    plan_name: &'static str,
    entries: i64,
    rows: Vec<IndexRow>,
}

impl OfferedIndex {
    fn new(plan_name: &'static str, rows: Vec<IndexRow>) -> Self {
        Self {
            plan_name,
            entries: 1,
            rows,
        }
    }
}

/// The rows of an [`OfferedIndex`].
struct OfferedRows {
    rows: std::vec::IntoIter<IndexRow>,
    read: u64,
}

impl Cursor for OfferedRows {
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
        let row = self.rows.next();
        self.read += u64::from(row.is_some());
        Ok(row)
    }

    fn read_count(&self) -> u64 {
        self.read
    }
}

impl QueryIndex for OfferedIndex {
    fn index_name(&self) -> &'static str {
        "offered"
    }

    fn minimum_cost(&self) -> f64 {
        1.0
    }

    fn plans(
        &self,
        filter: &Filter,
        _: &[OrderEntry],
        _: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        let mut plan = IndexPlan::new(self.plan_name.to_owned(), filter.clone());
        plan.estimated_entry_count = self.entries;
        Ok(vec![plan])
    }

    fn plan_description(
        &self,
        plan: &IndexPlan,
        _: &QueryContext<'_>,
    ) -> Result<String, QueryError> {
        Ok(format!("offered {}", plan.plan_name))
    }

    fn cost_info(&self, _: &IndexPlan) -> String {
        String::new()
    }

    fn query<'a>(
        &self,
        _: &IndexPlan,
        _: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        Ok(Box::new(OfferedRows {
            rows: self.rows.clone().into_iter(),
            read: 0,
        }))
    }
}

fn row(path: &str) -> IndexRow {
    IndexRow::new(path.to_owned())
}

/// A Lucene document row of `/content/t/a` as the cursor builds it.
fn document(explanation: Option<&str>, excerpts: ExcerptMap) -> IndexRow {
    ResultRow::document(
        "/content/t/a".to_owned(),
        1.5,
        explanation.map(str::to_owned),
        false,
        excerpts,
    )
    .row
}

fn null_message_npe() -> String {
    "java.lang.NullPointerException: ".to_owned()
}

// `IndexResultRow.getValue` of a Lucene document (probed, `row-*`): a
// `null` explanation, the `null` suggestion and a `null` excerpt map throw
// when read; a computed map without the column reads as null.
#[test]
fn a_lucene_row_throws_for_what_it_computes_lazily() {
    let error = |row: &IndexRow, column: &str| {
        row.column(column)
            .expect_err("Oak's getValue throws")
            .to_string()
    };
    let plain = document(None, ExcerptMap::Null);
    assert_eq!(error(&plain, "oak:scoreExplanation"), null_message_npe());
    assert_eq!(error(&plain, "rep:suggest()"), null_message_npe());
    assert_eq!(error(&plain, "rep:spellcheck()"), null_message_npe());
    let excerpt_npe = "java.lang.NullPointerException: Cannot invoke \"java.util.Map.get(Object)\" \
                       because \"this.resultRow.excerpts\" is null";
    assert_eq!(error(&plain, "rep:excerpt"), excerpt_npe);
    assert_eq!(error(&plain, "rep:excerpt(text)"), excerpt_npe);
    assert_eq!(plain.column("rep:facet(kind)"), Ok(None));
    assert!(plain.column("jcr:score").expect("a score").is_some());
    let explained = document(Some("explained"), ExcerptMap::Computed);
    assert!(
        explained
            .column("oak:scoreExplanation")
            .expect("set")
            .is_some()
    );
    assert_eq!(explained.column("rep:excerpt(text)"), Ok(None));
    let mut virtual_row = row("/");
    virtual_row.is_virtual = true;
    fail_virtual_row_columns(&mut virtual_row);
    assert_eq!(
        error(&virtual_row, "oak:scoreExplanation"),
        null_message_npe()
    );
    assert_eq!(error(&virtual_row, "rep:excerpt"), excerpt_npe);
    assert_eq!(virtual_row.column("rep:suggest()"), Ok(None));
}

// The column is read by `QueryImpl.currentRow` while iterating: a selected
// failing column throws at its row, after the rows before it; a query
// that does not read it, or a row the selector rejects first, never
// throws.
#[test]
fn a_failing_column_throws_only_where_it_is_read() {
    let failing = |path: &str| {
        let mut row = row(path);
        row.fail_column(
            "oak:scoreExplanation",
            QueryError::new(NULL_POINTER, String::new()),
        );
        row
    };
    let index = OfferedIndex::new(
        "/oak:index/offered",
        vec![row("/content/t/b"), failing("/content/t/a")],
    );
    let selected = run_offering(
        s1(),
        &request("SELECT [jcr:path], [oak:scoreExplanation] FROM [nt:unstructured]"),
        &Settings::IMAGE,
        &[&index],
    );
    let error = selected.error();
    assert_eq!(error.phase, ErrorPhase::WhileIterating);
    assert_eq!(error.to_string(), null_message_npe());
    // The JCR caller's look-ahead: `/content/t/b` was fetched, then the
    // failing row was read before it was handed over.
    assert!(selected.collected.rows.is_empty());
    assert!(selected.collected.columns.is_some());
    let unread = run_offering(
        s1(),
        &request("SELECT [jcr:path] FROM [nt:unstructured]"),
        &Settings::IMAGE,
        &[&index],
    );
    assert_eq!(unread.ok(), 2);
    // `/content/f` is a `sling:Folder`: the type check rejects it before
    // `currentRow` reads its columns.
    let rejected = OfferedIndex::new(
        "/oak:index/offered",
        vec![failing("/content/f"), row("/content/t/c")],
    );
    let typed = run_offering(
        s1(),
        &request("SELECT [jcr:path], [oak:scoreExplanation] FROM [nt:unstructured]"),
        &Settings::IMAGE,
        &[&rejected],
    );
    assert_eq!(typed.ok(), 1);
    assert_eq!(typed.paths(), ["/content/t/c"]);
}

// A Lucene document whose filter had no `rep:excerpt` restriction (the
// excerpt only orders the rows) has a `null` excerpt map: ordering by it
// reads `excerpts.get(…)` and throws Oak's helpful NPE (probed
// `row-excerpt-*`); selecting it would have asked for the map.
#[test]
fn ordering_by_an_excerpt_that_was_not_asked_for_throws() {
    let index = OfferedIndex::new(
        "/oak:index/offered",
        vec![document(Some("explained"), ExcerptMap::Null)],
    );
    let ordered = run_offering(
        s1(),
        &request("SELECT [jcr:path] FROM [nt:unstructured] ORDER BY [rep:excerpt]"),
        &Settings::IMAGE,
        &[&index],
    );
    assert_eq!(
        ordered.error().to_string(),
        "java.lang.NullPointerException: Cannot invoke \"java.util.Map.get(Object)\" because \
         \"this.resultRow.excerpts\" is null"
    );
    assert!(ordered.collected.rows.is_empty());
    let computed = OfferedIndex::new(
        "/oak:index/offered",
        vec![document(Some("explained"), ExcerptMap::Computed)],
    );
    let selected = run_offering(
        s1(),
        &request("SELECT [jcr:path], [rep:excerpt] FROM [nt:unstructured] ORDER BY [rep:excerpt]"),
        &Settings::IMAGE,
        &[&computed],
    );
    assert_eq!(selected.ok(), 1);
}

// A facet count that fails (`new RuntimeException(e)`, probed
// `row-facet-*`) throws for every `rep:facet…` column read, and only then.
#[test]
fn a_failing_facet_count_throws_when_a_facet_column_is_read() {
    let mut faceted = row("/content/t/a");
    faceted.fail_columns_with_prefix(
        "rep:facet",
        QueryError::new(
            "java.lang.RuntimeException",
            "java.io.IOException: unreadable facets",
        ),
    );
    let index = OfferedIndex::new("/oak:index/offered", vec![faceted]);
    let read = run_offering(
        s1(),
        &request("SELECT [rep:facet(kind)] FROM [nt:unstructured]"),
        &Settings::IMAGE,
        &[&index],
    );
    assert_eq!(
        read.error().to_string(),
        "java.lang.RuntimeException: java.io.IOException: unreadable facets"
    );
    assert_eq!(read.error().phase, ErrorPhase::WhileIterating);
    let unread = run_offering(
        s1(),
        &request("SELECT [jcr:path] FROM [nt:unstructured]"),
        &Settings::IMAGE,
        &[&index],
    );
    assert_eq!(unread.ok(), 1);
}

/// Two offered advanced indexes of equal cost, named `first` then
/// `second` (`""` is Java's `null`), and what the statement gives.
fn tie(first: &'static str, second: &'static str, statement: &str) -> super::Run {
    let first = OfferedIndex::new(first, Vec::new());
    let second = OfferedIndex::new(second, Vec::new());
    run_offering(
        s1(),
        &request(statement),
        &Settings::IMAGE,
        &[&first, &second],
    )
}

// QueryImpl's tie-break, `p.getPlanName().compareTo(bestPlan.getPlanName())`
// (probed `tie-*`): a `null` name on either side of an exact tie throws
// while preparing, before any row, for EXPLAIN and MEASURE too; named
// plans take the lower name; a cheaper `null`-named plan wins outright.
#[test]
fn a_null_plan_name_in_an_exact_tie_throws_before_the_rows() {
    let select = "SELECT * FROM [nt:base] WHERE [x] = 1";
    let challenger_null = "java.lang.NullPointerException: Cannot invoke \
        \"String.compareTo(String)\" because the return value of \
        \"org.apache.jackrabbit.oak.spi.query.QueryIndex$IndexPlan.getPlanName()\" is null";
    for (first, second, expected) in [
        ("a", "", challenger_null),
        ("", "", challenger_null),
        (
            "",
            "b",
            "java.lang.NullPointerException: Cannot read field \"value\" because \
             \"anotherString\" is null",
        ),
    ] {
        for prefix in ["", "EXPLAIN ", "MEASURE "] {
            let run = tie(first, second, &format!("{prefix}{select}"));
            let error = run.error();
            assert_eq!(error.to_string(), expected, "{first:?} {second:?} {prefix}");
            assert_eq!(error.phase, ErrorPhase::BeforeRows);
            assert!(run.collected.columns.is_none());
        }
    }
    let named = tie("b", "a", &format!("EXPLAIN {select}"));
    named.ok();
    assert_eq!(
        named.values()[0][0],
        "[nt:base] as [nt:base] /* offered a */"
    );
    let cheaper = {
        let first = OfferedIndex::new("a", Vec::new());
        let mut second = OfferedIndex::new("", Vec::new());
        second.entries = 0;
        run_offering(
            s1(),
            &request(&format!("EXPLAIN {select}")),
            &Settings::IMAGE,
            &[&first, &second],
        )
    };
    cheaper.ok();
    assert_eq!(
        cheaper.values()[0][0],
        "[nt:base] as [nt:base] /* offered  */"
    );
}
