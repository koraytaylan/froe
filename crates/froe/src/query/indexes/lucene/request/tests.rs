//! `getLuceneRequest`'s query texts for QI §8.2 #5–#13 and #17 over
//! its fixture definition: `status {propertyIndex, ordered}`, `count
//! {propertyIndex, ordered, type=Long}`, `price {propertyIndex,
//! type=Double}` and `marker {propertyIndex, nullCheckEnabled}`, with
//! `evaluatePathRestrictions`.

use super::{
    FunctionQuery, RequestInput, RequestPlan, RequestProperty, RequestReader, lucene_request, sort,
};
use crate::index::lucene::search::api::{LeafReaderView, Query, Term};
use crate::index::lucene::search::reader::segment::MemoryDirectory;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::searcher::{SortField, SortType};
use crate::index::lucene::search::text::query_text::query_to_string;
use crate::query::QueryError;
use crate::query::indexes::property::test_support::{filter, hash_set_order};
use crate::query::model::ast::Operator;
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{IndexPlan, OrderEntry};
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};

/// The planner's result for the fixture definition's one rule.
struct Plan {
    definitions: Vec<RequestProperty>,
    sorted: Vec<RequestProperty>,
    primary_type_indexed: bool,
    node_type_restriction: bool,
    transformed: Option<(&'static str, i32)>,
    function: Option<&'static str>,
}

impl Plan {
    fn fixture() -> Self {
        Self {
            definitions: vec![
                definition("status", None, false),
                definition("count", Some(PropertyType::Long), false),
                definition("price", Some(PropertyType::Double), false),
                definition("marker", None, false),
                definition("stamp", Some(PropertyType::Date), false),
                definition("tagged", None, true),
            ],
            sorted: Vec::new(),
            primary_type_indexed: false,
            node_type_restriction: false,
            transformed: None,
            function: None,
        }
    }
}

fn definition(
    name: &str,
    property_type: Option<PropertyType>,
    not_null_check_enabled: bool,
) -> RequestProperty {
    RequestProperty {
        name: name.to_owned(),
        property_type,
        not_null_check_enabled,
    }
}

impl RequestPlan for Plan {
    fn evaluate_non_full_text_constraints(&self) -> bool {
        true
    }
    fn evaluate_node_type_restriction(&self) -> bool {
        self.node_type_restriction
    }
    fn evaluate_node_name_restriction(&self) -> bool {
        true
    }
    fn evaluate_path_restrictions(&self) -> bool {
        true
    }
    fn primary_type_indexed(&self) -> bool {
        self.primary_type_indexed
    }
    fn mixin_types_indexed(&self) -> bool {
        false
    }
    fn is_path_transformed(&self) -> bool {
        self.transformed.is_some()
    }
    fn parent_path_segment(&self) -> &str {
        self.transformed.map_or("", |(segment, _)| segment)
    }
    fn parent_depth(&self) -> i32 {
        self.transformed.map_or(0, |(_, depth)| depth)
    }
    fn property_definition(&self, restriction_name: &str) -> Option<&RequestProperty> {
        self.definitions
            .iter()
            .find(|definition| definition.name == restriction_name)
    }
    fn property_name<'name>(&'name self, restriction_name: &'name str) -> &'name str {
        restriction_name
    }
    fn ordered_properties(&self) -> &[RequestProperty] {
        &self.sorted
    }
    fn function_name(&self) -> Option<&str> {
        self.function
    }
}

/// A function that contributes its query.
struct Function(Option<Query>);

impl FunctionQuery for Function {
    fn function_query(
        &self,
        _plan: &IndexPlan,
        _leaves: Option<&[&dyn LeafReaderView]>,
    ) -> Result<Option<Query>, QueryError> {
        Ok(self.0.clone())
    }
}

/// A `[nt:unstructured]` selector's filter, path `path` restricted by
/// `restriction`.
fn unstructured(restriction: PathRestriction, path: &str) -> Filter {
    let mut filter = filter(restriction, path);
    filter.matches_all_types = false;
    filter
}

fn restrict(
    filter: &mut Filter,
    name: &str,
    operator: Operator,
    value: impl Into<Option<PropertyValue>>,
) {
    filter
        .restrict_property(name, operator, value.into(), None, NO_STORE)
        .expect("restricted");
}

fn string(text: &str) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(text.into()))
}

fn long(number: i64) -> PropertyValue {
    PropertyValue::single(PropertyType::Long, Value::Long(number))
}

fn double(number: f64) -> PropertyValue {
    PropertyValue::single(PropertyType::Double, Value::Double(number))
}

/// The request built while planning (EXPLAIN), or its error.
fn planned(plan: &IndexPlan, result: &Plan, function: &Function) -> Result<Query, QueryError> {
    lucene_request(RequestInput {
        plan,
        plan_result: result,
        full_text: None,
        function,
        reader: None,
        binaries: NO_STORE,
        clause_limit: 1024,
    })
}

/// EXPLAIN's `luceneQuery` text for `filter` over the fixture.
fn explained(filter: Filter) -> String {
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    query_to_string(&planned(&plan, &Plan::fixture(), &Function(None)).expect("a query"))
}

/// The scoring index of `search::scoring` (two segments).
fn scoring_directory() -> MemoryDirectory {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lucene-scoring-index.txt");
    let text = std::fs::read_to_string(path).expect("the fixture");
    let mut directory = MemoryDirectory::default();
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let (name, hex) = line.split_once('\t').expect("name and bytes");
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
            .collect();
        directory.files.insert(name.to_owned(), bytes);
    }
    directory
}

#[test]
fn node_type_clauses_come_in_the_type_sets_hash_order() {
    // QI §8.2 #5.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    for name in ["my:type", "my:sub", "my:other"] {
        filter.primary_types.insert(name.to_owned());
    }
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let mut result = Plan::fixture();
    result.primary_type_indexed = true;
    let text = query_to_string(&planned(&plan, &result, &Function(None)).expect("a query"));
    let expected: Vec<String> = hash_set_order(&["my:type", "my:sub", "my:other"])
        .iter()
        .map(|name| format!("jcr:primaryType:{name}"))
        .collect();
    assert_eq!(text, expected.join(" "));
    // Without `propertyIndex` on `jcr:primaryType` there is no clause.
    let query = planned(&plan, &Plan::fixture(), &Function(None)).expect("a query");
    assert_eq!(query_to_string(&query), "*:*");
}

/// Task 1375 review finding F7b: a selector type whose
/// `jcr:nodeTypeName` is not a NAME puts `null` into its primary types,
/// and `new Term(JCR_PRIMARYTYPE, null)` throws (which `loadDocs` catches:
/// no rows, `tests/fixtures/query-review-1375-f7b/out/indexed.tsv`). A rule
/// that does not index `jcr:primaryType` never reaches it.
#[test]
fn a_null_type_name_fails_the_node_type_clause() {
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    filter.node_type_name = None;
    filter.primary_types.insert("my:sub".to_owned());
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let mut result = Plan::fixture();
    result.primary_type_indexed = true;
    let error = planned(&plan, &result, &Function(None)).expect_err("the term's NPE");
    assert_eq!(error.java_class, "java.lang.NullPointerException");
    let query = planned(&plan, &Plan::fixture(), &Function(None)).expect("a query");
    assert_eq!(query_to_string(&query), "*:*");
}

#[test]
fn direct_children_are_an_ancestor_and_a_depth() {
    // QI §8.2 #6.
    let text = explained(unstructured(PathRestriction::DirectChildren, "/content/q"));
    assert_eq!(text, "+:ancestors:/content/q +:depth:[3 TO 3]");
    // A definition below the root relativizes the path.
    let mut plan = IndexPlan::new(
        "/content/oak:index/qtest".to_owned(),
        unstructured(PathRestriction::DirectChildren, "/content/q"),
    );
    "/content".clone_into(&mut plan.path_prefix);
    let query = planned(&plan, &Plan::fixture(), &Function(None)).expect("a query");
    assert_eq!(query_to_string(&query), "+:ancestors:/q +:depth:[2 TO 2]");
    // Descendants: the ancestor term, none for the root.
    assert_eq!(
        explained(unstructured(PathRestriction::AllChildren, "/content/q")),
        ":ancestors:/content/q"
    );
    assert_eq!(
        explained(unstructured(PathRestriction::AllChildren, "/")),
        "*:*"
    );
}

#[test]
fn exact_and_parent_paths_are_path_terms() {
    // QI §8.2 #7.
    assert_eq!(
        explained(unstructured(PathRestriction::Exact, "/content/q/n1")),
        ":path:/content/q/n1"
    );
    assert_eq!(
        explained(unstructured(PathRestriction::Parent, "/content/q/n1")),
        ":path:/content/q"
    );
    assert_eq!(
        explained(unstructured(PathRestriction::Parent, "/")),
        ":path:///"
    );
    // A relative-property plan appends the parent segment, unless it
    // holds a `*` element.
    let mut result = Plan::fixture();
    result.transformed = Some(("/jcr:content", 1));
    let plan = IndexPlan::new(
        "/oak:index/qtest".to_owned(),
        unstructured(PathRestriction::Exact, "/content/q/n1"),
    );
    let query = planned(&plan, &result, &Function(None)).expect("a query");
    assert_eq!(query_to_string(&query), ":path:/content/q/n1/jcr:content");
    result.transformed = Some(("/*/x", 2));
    let query = planned(&plan, &result, &Function(None)).expect("a query");
    assert_eq!(query_to_string(&query), "*:*");
}

#[test]
fn property_clauses_come_in_the_names_hash_order() {
    // QI §8.2 #8: `[price] = 2.5 and [status] = 'a' and [count] > 3`.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "price", Operator::Equal, double(2.5));
    restrict(&mut filter, "status", Operator::Equal, string("a"));
    restrict(&mut filter, "count", Operator::GreaterThan, long(3));
    let expected: Vec<&str> = hash_set_order(&["price", "status", "count"])
        .iter()
        .map(|name| match name.as_str() {
            "price" => "+price:[2.5 TO 2.5]",
            "status" => "+status:a",
            _ => "+count:{3 TO *]",
        })
        .collect();
    assert_eq!(explained(filter), expected.join(" "));
}

#[test]
fn like_is_always_a_wildcard_query() {
    // QI §8.2 #9.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "status", Operator::Like, string("ab%"));
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let query = planned(&plan, &Plan::fixture(), &Function(None)).expect("a query");
    assert!(matches!(query, Query::Wildcard { .. }), "{query:?}");
    assert_eq!(query_to_string(&query), "status:ab*");
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "status", Operator::Like, string("a\\%b_%"));
    assert_eq!(explained(filter), "status:a\\%b?*");
    // A lone surrogate reaches the term as `UTF16toUTF8` writes it.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    filter
        .restrict_property_units(
            "status",
            Operator::Like,
            &[u16::from(b'a'), 0xD800, u16::from(b'%')],
            None,
            NO_STORE,
        )
        .expect("restricted");
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let query = planned(&plan, &Plan::fixture(), &Function(None)).expect("a query");
    let Query::Wildcard { term, .. } = query else {
        panic!("a wildcard: {query:?}");
    };
    assert_eq!(term.bytes, b"a\xEF\xBF\xBD*");
}

#[test]
fn double_is_not_null_starts_at_the_smallest_positive_double() {
    // QI §8.2 #10: 0.0 and negatives are outside the range.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "price", Operator::NotEqual, None);
    assert_eq!(
        explained(filter),
        "price:[4.9E-324 TO 1.7976931348623157E308]"
    );
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "status", Operator::NotEqual, None);
    assert_eq!(explained(filter), "status:[* TO *]");
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "tagged", Operator::NotEqual, None);
    assert_eq!(explained(filter), ":notNullProps:tagged");
}

#[test]
fn not_equal_alone_gains_a_match_all() {
    // QI §8.2 #11.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "status", Operator::NotEqual, string("a"));
    assert_eq!(explained(filter), "-status:a *:*");
    // Beside another query it is unwrapped into the outer query.
    let mut filter = unstructured(PathRestriction::Exact, "/content");
    restrict(&mut filter, "count", Operator::NotEqual, long(7));
    assert_eq!(explained(filter), "+:path:/content -count:[7 TO 7]");
}

#[test]
fn is_null_is_a_null_props_term() {
    // QI §8.2 #12.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "marker", Operator::Equal, None);
    assert_eq!(explained(filter), ":nullProps:marker");
    // A restriction without a definition adds nothing; while planning
    // the empty list is a match-all.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "unindexed", Operator::Equal, None);
    assert_eq!(explained(filter), "*:*");
}

#[test]
fn an_order_by_without_restrictions_queries_existence_and_sorts() {
    // QI §8.2 #13.
    let order = |name: &str, descending: bool| OrderEntry {
        property_name: name.into(),
        property_type: None,
        descending,
    };
    let mut plan = IndexPlan::new(
        "/oak:index/qtest".to_owned(),
        unstructured(PathRestriction::NoRestriction, "/"),
    );
    plan.sort_order = Some(vec![
        order("jcr:score", true),
        order("count", true),
        order("status", false),
    ]);
    let mut result = Plan::fixture();
    result.sorted = vec![
        definition("count", Some(PropertyType::Long), false),
        definition("status", None, false),
    ];
    let query = planned(&plan, &result, &Function(None)).expect("a query");
    assert_eq!(
        query_to_string(&query),
        "+count:[-9223372036854775808 TO 9223372036854775807] +status:[* TO *]"
    );
    assert_eq!(
        sort::sort(&plan, &result).expect("a sort"),
        Some(vec![
            SortField {
                field: ":dvcount".to_owned(),
                sort_type: SortType::Long,
                reverse: true,
            },
            SortField {
                field: ":dvstatus".to_owned(),
                sort_type: SortType::String,
                reverse: false,
            },
        ])
    );
    // `jcr:score` alone: score order, no sort.
    plan.sort_order = Some(vec![order("jcr:score", false)]);
    assert_eq!(sort::sort(&plan, &result).expect("no sort"), None);
    // More entries than ordered properties: `ArrayList.get`'s error.
    plan.sort_order = Some(vec![
        order("a", false),
        order("b", false),
        order("c", false),
    ]);
    let error = sort::sort(&plan, &result).expect_err("out of bounds");
    assert_eq!(error.java_class, "java.lang.IndexOutOfBoundsException");
    assert_eq!(error.message, "Index 2 out of bounds for length 2");
}

#[test]
fn like_on_a_long_property_fails() {
    // QI §8.2 #17: `[count] like '1%'` converts the pattern as a bound.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "count", Operator::Like, string("1%"));
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let error = planned(&plan, &Plan::fixture(), &Function(None)).expect_err("no query");
    assert_eq!(error.java_class, "java.lang.NumberFormatException");
    assert_eq!(error.message, "For input string: \"1%\"");
}

#[test]
fn dates_are_epoch_millisecond_ranges() {
    let date = |text: &str| PropertyValue::single(PropertyType::Date, Value::Date(text.to_owned()));
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(
        &mut filter,
        "stamp",
        Operator::GreaterOrEqual,
        date("2020-01-01T00:00:00.000Z"),
    );
    assert_eq!(explained(filter), "stamp:[1577836800000 TO *]");
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "stamp", Operator::Like, string("2020%"));
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    assert!(planned(&plan, &Plan::fixture(), &Function(None)).is_err());
}

#[test]
fn in_lists_are_should_clauses() {
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    let list = vec![string("a"), string("b")];
    filter
        .restrict_property_as_list("status", list, NO_STORE)
        .expect("restricted");
    assert_eq!(explained(filter), "status:a status:b");
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    let list = vec![long(1), long(2)];
    filter
        .restrict_property_as_list("count", list, NO_STORE)
        .expect("restricted");
    assert_eq!(explained(filter), "count:[1 TO 1] count:[2 TO 2]");
}

/// The request built while planning under `limit` clauses.
fn planned_within(plan: &IndexPlan, limit: usize) -> Result<Query, QueryError> {
    lucene_request(RequestInput {
        plan,
        plan_result: &Plan::fixture(),
        full_text: None,
        function: &Function(None),
        reader: None,
        binaries: NO_STORE,
        clause_limit: limit,
    })
}

/// The class and message of `error`.
fn thrown(error: &QueryError) -> (&str, &str) {
    (error.java_class.as_str(), error.message.lossy())
}

/// `TooManyClauses` under the image's limit.
const TOO_MANY: (&str, &str) = (
    "org.apache.lucene.search.BooleanQuery$TooManyClauses",
    "maxClauseCount is set to 1024",
);

#[test]
fn an_in_list_throws_too_many_clauses_at_the_add_past_the_limit() {
    // `count` is a LONG: each value is converted, then added; the
    // 1025th add throws before a later value is converted, while a
    // 1025th value that does not convert throws first.
    let in_list = |values: Vec<PropertyValue>| {
        let mut filter = unstructured(PathRestriction::NoRestriction, "/");
        filter
            .restrict_property_as_list("count", values, NO_STORE)
            .expect("restricted");
        IndexPlan::new("/oak:index/qtest".to_owned(), filter)
    };
    let longs = |count: i64| (1..=count).map(long).collect::<Vec<_>>();
    let mut past = longs(1025);
    past.push(string("x"));
    let error = planned_within(&in_list(past), 1024).expect_err("too many");
    assert_eq!(thrown(&error), TOO_MANY);
    let mut converted_first = longs(1024);
    converted_first.push(string("x"));
    let error = planned_within(&in_list(converted_first), 1024).expect_err("no number");
    assert_eq!(
        thrown(&error),
        ("java.lang.NumberFormatException", "For input string: \"x\"")
    );
    let Query::Boolean { clauses, .. } =
        planned_within(&in_list(longs(1024)), 1024).expect("a query")
    else {
        panic!("a boolean");
    };
    assert_eq!(clauses.len(), 1024);
}

#[test]
fn an_earlier_clause_limit_wins_over_a_later_conversion_failure() {
    // The `price` list throws at its add before `count`'s query is
    // built; a walk of the finished request would have met `count`'s
    // conversion failure first.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    let prices = (0..1025).map(|i| double(f64::from(i))).collect();
    filter
        .restrict_property_as_list("price", prices, NO_STORE)
        .expect("restricted");
    restrict(&mut filter, "count", Operator::Equal, string("x"));
    let first = filter
        .property_restrictions
        .values()
        .next()
        .map(|restriction| restriction.property_name.clone());
    assert_eq!(
        first.as_ref().and_then(|text| text.as_str()),
        Some("price"),
        "the names' hash order"
    );
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let error = planned_within(&plan, 1024).expect_err("a failure");
    assert_eq!(thrown(&error), TOO_MANY);
}

#[test]
fn the_wraps_add_under_the_limit() {
    // Three restrictions are three adds to the outer `BooleanQuery`.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "status", Operator::Equal, string("a"));
    restrict(&mut filter, "count", Operator::Equal, long(1));
    restrict(&mut filter, "price", Operator::Equal, double(1.0));
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let error = planned_within(&plan, 2).expect_err("too many");
    assert_eq!(thrown(&error), (TOO_MANY.0, "maxClauseCount is set to 2"));
    assert!(planned_within(&plan, 3).is_ok());
    // A lone NOT gains its match-all by an add, past a limit of one.
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "status", Operator::NotEqual, string("a"));
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let error = planned_within(&plan, 1).expect_err("too many");
    assert_eq!(thrown(&error), (TOO_MANY.0, "maxClauseCount is set to 1"));
    assert!(planned_within(&plan, 2).is_ok());
}

#[test]
fn path_and_node_name_restrictions() {
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "jcr:path", Operator::Equal, string("/a\\b"));
    assert_eq!(explained(filter), ":path:/ab");
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, ":localname", Operator::Like, string("n_%"));
    assert_eq!(explained(filter), ":nodeName:n?*");
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(
        &mut filter,
        ":localname",
        Operator::GreaterThan,
        string("n"),
    );
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let error = planned(&plan, &Plan::fixture(), &Function(None)).expect_err("refused");
    assert_eq!(error.java_class, "java.lang.IllegalStateException");
    assert_eq!(
        error.message,
        "For nodeName queries only EQUALS and LIKE are supported (n.."
    );
}

#[test]
fn the_reference_constraint_covers_every_indexed_field() {
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "*", Operator::Equal, string("u-1"));
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    // Planning: the placeholder term.
    let query = planned(&plan, &Plan::fixture(), &Function(None)).expect("a query");
    assert_eq!(query_to_string(&query), "*:u-1");
    // Executing: one SHOULD term per indexed field, in `HashSet` order.
    let directory = scoring_directory();
    let view = IndexReaderView::open(&directory)
        .expect("the index opens")
        .expect("a commit");
    let fields = view.indexed_fields().expect("the fields");
    let query = lucene_request(RequestInput {
        plan: &plan,
        plan_result: &Plan::fixture(),
        full_text: None,
        function: &Function(None),
        reader: Some(RequestReader {
            view: &view,
            leaves: &[],
        }),
        binaries: NO_STORE,
        clause_limit: 1024,
    })
    .expect("a query");
    let Query::Boolean { clauses, .. } = query else {
        panic!("a boolean: {query:?}");
    };
    let terms: Vec<String> = clauses
        .iter()
        .map(|(clause, _)| match clause {
            Query::Term { term, .. } => {
                assert_eq!(term.bytes, b"u-1");
                term.field.clone().into_lossy()
            }
            other => panic!("a term: {other:?}"),
        })
        .collect();
    assert_ne!(terms, Vec::<String>::new());
    assert_eq!(terms, fields.iter().map(str::to_owned).collect::<Vec<_>>());
}

#[test]
fn an_executed_request_with_no_query_fails() {
    let filter = unstructured(PathRestriction::NoRestriction, "/");
    let text = filter.to_java_string(NO_STORE).expect("the text");
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let directory = scoring_directory();
    let view = IndexReaderView::open(&directory)
        .expect("the index opens")
        .expect("a commit");
    let execute = |result: &Plan| {
        lucene_request(RequestInput {
            plan: &plan,
            plan_result: result,
            full_text: None,
            function: &Function(None),
            reader: Some(RequestReader {
                view: &view,
                leaves: &[],
            }),
            binaries: NO_STORE,
            clause_limit: 1024,
        })
    };
    let error = execute(&Plan::fixture()).expect_err("no query");
    assert_eq!(error.java_class, "java.lang.IllegalStateException");
    assert_eq!(error.message, format!("No query created for filter {text}"));
    // A node-type-only plan matches every document.
    let mut result = Plan::fixture();
    result.node_type_restriction = true;
    assert_eq!(
        execute(&result).expect("a query"),
        Query::MatchAll { boost: 1.0 }
    );
}

#[test]
fn a_function_replaces_the_property_clauses() {
    let mut filter = unstructured(PathRestriction::Exact, "/content");
    restrict(
        &mut filter,
        "native*lucene",
        Operator::Equal,
        string("title:x"),
    );
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let mut result = Plan::fixture();
    result.function = Some("native*lucene");
    let native = Query::Term {
        term: Term {
            field: "title".into(),
            bytes: b"x".to_vec(),
        },
        boost: 1.0,
    };
    let query = planned(&plan, &result, &Function(Some(native))).expect("a query");
    assert_eq!(query_to_string(&query), "title:x");
    // A MoreLikeThis placeholder never reaches an EXPLAIN tree.
    let placeholder = Query::MoreLikeThis {
        query_string: "stream.body=x".to_owned(),
        boost: 1.0,
    };
    let query = planned(&plan, &result, &Function(Some(placeholder))).expect("a query");
    assert_eq!(query, Query::MatchAll { boost: 1.0 });
}

#[test]
fn the_full_text_query_comes_first() {
    let mut filter = unstructured(PathRestriction::NoRestriction, "/");
    restrict(&mut filter, "status", Operator::Equal, string("a"));
    let plan = IndexPlan::new("/oak:index/qtest".to_owned(), filter);
    let full_text = Query::Term {
        term: Term {
            field: ":fulltext".into(),
            bytes: b"hello".to_vec(),
        },
        boost: 1.0,
    };
    let query = lucene_request(RequestInput {
        plan: &plan,
        plan_result: &Plan::fixture(),
        full_text: Some(full_text),
        function: &Function(None),
        reader: None,
        binaries: NO_STORE,
        clause_limit: 1024,
    })
    .expect("a query");
    assert_eq!(query_to_string(&query), "+:fulltext:hello +status:a");
}
