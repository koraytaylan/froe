//! End to end with test indexes offered beside the store's own: the
//! columns an index row computes only when read (the 1338 follow-up's
//! lazy `IndexRow` columns) and the tie-break between advanced plans of
//! equal cost whose name is `null` (a compatVersion 1 `LuceneIndex` plan),
//! and the type tests on the selector's index (`FulltextQueryIndex`,
//! `NativeQueryIndex`) that decide whether a full-text or native condition
//! is evaluated on the node.
//! Oak's texts were probed in the image (`tests/fixtures/query-engine/`).

use crate::query::indexes::lucene::cursor::{ExcerptMap, ResultRow, fail_virtual_row_columns};
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{
    Cursor, IndexPlan, IndexRow, OrderEntry, QueryContext, QueryIndex,
};
use crate::query::model::values::conversion::{NO_STORE, NULL_POINTER};
use crate::query::{ErrorPhase, QueryError};

use super::{request, run_offering, s1};
use crate::query::model::settings::Settings;

/// An advanced index answering every filter with one plan of cost
/// `1 + entries` named `plan_name`, whose cursor returns `rows`.
struct OfferedIndex {
    plan_name: &'static str,
    entries: i64,
    rows: Vec<IndexRow>,
    /// `instanceof FulltextQueryIndex`.
    full_text: bool,
    /// `instanceof NativeQueryIndex`.
    native: bool,
    /// The text of every filter queried (`FilterImpl.toString`).
    filters: std::sync::Mutex<Vec<String>>,
}

impl OfferedIndex {
    fn new(plan_name: &'static str, rows: Vec<IndexRow>) -> Self {
        Self {
            plan_name,
            entries: 1,
            rows,
            full_text: false,
            native: false,
            filters: std::sync::Mutex::new(Vec::new()),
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

    fn is_full_text_query_index(&self) -> bool {
        self.full_text
    }

    fn is_native_query_index(&self) -> bool {
        self.native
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
    ) -> Result<crate::query::model::values::JavaText, QueryError> {
        Ok(format!("offered {}", plan.plan_name).into())
    }

    fn cost_info(&self, _: &IndexPlan) -> String {
        String::new()
    }

    fn query<'a>(
        &self,
        plan: &IndexPlan,
        _: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        let text = plan.filter.java_text(NO_STORE)?;
        self.filters
            .lock()
            .expect("not poisoned")
            .push(String::from_utf16_lossy(&text));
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
    "java.lang.NullPointerException".to_owned()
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
            QueryError::java(NULL_POINTER, None),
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

// Review finding F4 (task 1375): `UnionQueryImpl.setMeasure` reaches both
// sides, and with a `rep:facet(…)` column `FacetMerger` reads the first row
// of each side's measuring iterator, whose rows have only MEASURE's
// columns: `ResultRowImpl.getValue`'s `Column not found`, rethrown by
// `FacetResult` as `new RuntimeException(e)` while iterating. Without a
// facet column the measured union answers its counts.
#[test]
fn a_measured_union_with_a_facet_column_fails_in_the_facet_merger() {
    let index = OfferedIndex::new(
        "/oak:index/offered",
        vec![row("/content/t/a"), row("/content/t/b")],
    );
    let union = |columns: &str| {
        format!(
            "MEASURE SELECT {columns} FROM [nt:unstructured] WHERE [a] = 1 \
             UNION SELECT {columns} FROM [nt:unstructured] WHERE [b] = 1"
        )
    };
    let faceted = run_offering(
        s1(),
        &request(&union("[rep:facet(title)]")),
        &Settings::IMAGE,
        &[&index],
    );
    assert_eq!(
        faceted.error().to_string(),
        "java.lang.RuntimeException: java.lang.IllegalArgumentException: \
         Column not found: rep:facet(title)"
    );
    assert_eq!(faceted.error().phase, ErrorPhase::WhileIterating);
    let plain = run_offering(
        s1(),
        &request(&union("[jcr:path]")),
        &Settings::IMAGE,
        &[&index],
    );
    assert!(plain.ok() > 0);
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

/// An [`OfferedIndex`] of the given kind returning `/content/t/a`, `b` and
/// `c`, none of whose nodes holds the word `zebra`.
fn kinded(full_text: bool, native: bool) -> OfferedIndex {
    let mut index = OfferedIndex::new(
        "/oak:index/offered",
        vec![
            row("/content/t/a"),
            row("/content/t/b"),
            row("/content/t/c"),
        ],
    );
    index.full_text = full_text;
    index.native = native;
    index
}

// `FullTextSearchImpl.evaluate`: under a `FulltextQueryIndex` (compatVersion
// 1's `AggregateIndex` is one, whatever its name) the index's rows stand,
// though the nodes would fail the condition; `CONTAINS(s.[p], …)` still
// asks that the property exist.
#[test]
fn a_full_text_index_is_trusted_whatever_its_name() {
    for native in [false, true] {
        let index = kinded(true, native);
        let run = run_offering(
            s1(),
            &request("SELECT [jcr:path] FROM [nt:base] AS s WHERE CONTAINS(s.*, 'zebra')"),
            &Settings::IMAGE,
            &[&index],
        );
        assert_eq!(run.ok(), 3);
        assert_eq!(
            run.paths(),
            ["/content/t/a", "/content/t/b", "/content/t/c"]
        );
        let either = run_offering(
            s1(),
            &request(
                "SELECT [jcr:path] FROM [nt:base] AS s \
                 WHERE CONTAINS(s.*, 'zebra') OR CONTAINS(s.*, 'crossing')",
            ),
            &Settings::IMAGE,
            &[&index],
        );
        assert_eq!(either.ok(), 3);
        let property = run_offering(
            s1(),
            &request("SELECT [jcr:path] FROM [nt:base] AS s WHERE CONTAINS(s.title, 'zebra')"),
            &Settings::IMAGE,
            &[&index],
        );
        assert_eq!(property.paths(), ["/content/t/c"]);
    }
}

// Under any other index the node is evaluated, which fails without
// `fullTextComparisonWithoutIndex`, and `evaluateStop` then ends the
// selector's cursor: one row read, none returned. This is what stopped
// compatVersion 1's rows after the first while froe keyed on the name.
#[test]
fn a_full_text_condition_under_another_index_stops_at_the_first_row() {
    let index = kinded(false, false);
    let run = run_offering(
        s1(),
        &request("MEASURE SELECT [jcr:path] FROM [nt:base] AS s WHERE CONTAINS(s.*, 'zebra')"),
        &Settings::IMAGE,
        &[&index],
    );
    assert_eq!(run.values(), [["query", "0"], ["s", "1"]]);
}

// `NativeFunctionImpl.evaluate` asks for a `NativeQueryIndex`: compatVersion
// 1's `AggregateIndex` is a `FulltextQueryIndex` but not one, so a native
// condition rejects every row it returns.
#[test]
fn a_native_condition_needs_a_native_index() {
    let statement = "SELECT [jcr:path] FROM [nt:base] AS s WHERE NATIVE(s, 'lucene', 'zebra')";
    let native = kinded(true, true);
    let run = run_offering(s1(), &request(statement), &Settings::IMAGE, &[&native]);
    assert_eq!(run.ok(), 3);
    let aggregate = kinded(true, false);
    let run = run_offering(s1(), &request(statement), &Settings::IMAGE, &[&aggregate]);
    assert_eq!(run.ok(), 0);
}

// Review finding E3 (task 1375): `OrImpl.restrictPushDownInList` gathers
// the values in a `LinkedHashSet<StaticOperandImpl>`, whose `equals` is
// the literal's `PropertyStateValue.equals` (`compareTo`): `-0.0` and
// `0.0` are two values, two `NaN`s one.
#[test]
fn a_pushed_down_in_list_keeps_values_by_oak_s_equality() {
    for (first, second, expected) in [
        ("-0.0", "0.0", "in(-0.0, 0.0)]"),
        ("NaN", "NaN", "in(NaN)]"),
    ] {
        let index = OfferedIndex::new("/oak:index/offered", Vec::new());
        let statement = format!(
            "SELECT [jcr:path] FROM [nt:unstructured] AS s \
             WHERE s.[d] = CAST('{first}' AS DOUBLE) \
             OR (s.[d] = CAST('{second}' AS DOUBLE) AND s.[n] = 1)"
        );
        let _ = run_offering(s1(), &request(&statement), &Settings::IMAGE, &[&index]);
        let filters = index.filters.lock().expect("not poisoned");
        assert!(
            filters.iter().any(|text| text.contains(expected)),
            "{expected}: {filters:?}"
        );
    }
}

// Review finding E4 (task 1375): `PropertyValueImpl.getPropertyExistence`
// builds a `PropertyExistenceImpl` no query binds, so the condition an
// `OR` pushes down restricts the filter with the name as written.
#[test]
fn a_pushed_down_derived_existence_keeps_its_name_as_written() {
    let index = OfferedIndex::new("/oak:index/offered", Vec::new());
    let statement = "SELECT [jcr:path] FROM [nt:unstructured] AS s \
                     WHERE s.[./x] = 1 OR s.[./x] > 5";
    let _ = run_offering(s1(), &request(statement), &Settings::IMAGE, &[&index]);
    let filters = index.filters.lock().expect("not poisoned");
    assert!(!filters.is_empty());
    for text in filters.iter() {
        assert!(text.contains("./x=[is not null]"), "{text}");
        assert!(!text.contains(" x=[is not null]"), "{text}");
    }
}

// Plan 0013 STATUS (owner 1375): an `OR`'s existence conditions are a
// `HashSet` intersection, and `retainAll` probes with each kept element,
// whose `equals` reads both names through its own query: a bound
// `[./x] IS NOT NULL` finds the derived `x`, the derived `x` does not
// find the bound `./x`. So the order of the `OR`'s children decides (a
// range, since `OrImpl.simplify` moves an equality after the others).
#[test]
fn an_or_s_existence_intersection_probes_with_the_kept_element() {
    let filter_of = |statement: &str| {
        let index = OfferedIndex::new("/oak:index/offered", Vec::new());
        let _ = run_offering(s1(), &request(statement), &Settings::IMAGE, &[&index]);
        let filters = index.filters.lock().expect("not poisoned");
        assert_eq!(filters.len(), 1, "{filters:?}");
        filters[0].clone()
    };
    let bound_first = filter_of(
        "SELECT [jcr:path] FROM [nt:unstructured] AS s \
         WHERE s.[./x] IS NOT NULL OR s.[x] > 1",
    );
    assert!(bound_first.contains("x=[is not null]"), "{bound_first}");
    let derived_first = filter_of(
        "SELECT [jcr:path] FROM [nt:unstructured] AS s \
         WHERE s.[x] > 1 OR s.[./x] IS NOT NULL",
    );
    assert!(!derived_first.contains("is not null"), "{derived_first}");
}
