//! `froe::query::run` end to end, through the public API, over a store
//! whose Lucene index froe's own reindex built (plan 0013 task 1365,
//! `wire-the-query-api`).
//!
//! The store is written by the independent encoder of
//! `support::property_index_layout`, with the node-type registry Oak's
//! selectors read (QL §4.4), a `nodetype` property index and a full-text
//! Lucene definition on the `async` lane; `froe index reindex` then writes
//! the definition's `:data` from the lane's checkpoint. The cases are QL
//! §14 #20–#21 and QE §14 #28–#34 over that store (F5's shape: content
//! under `/content/qe/l`), and the caller-side outcomes `run` owns: the
//! `bindValue` checks, the null message and a store read that misses a
//! segment.

#![allow(
    dead_code,
    reason = "the shared support module is larger than any one test binary uses"
)]

mod support;

use std::path::{Path, PathBuf};

use froe::query::model::values::{BinaryReference, PropertyType, PropertyValue, Value};
use froe::query::{
    ErrorPhase, Language, QueryColumns, QueryError, QueryRequest, QueryRow, RowSink, run,
};
use froe::store::Repository;
use froe::writer::index::reindex;
use support::property_index_layout::{Node, Property, write_repository_with_checkpoints};
use support::reindex_fixtures::{TestDirectory, definition, lucene_options};

/// What a run delivered.
#[derive(Default)]
struct Collected {
    columns: Option<QueryColumns>,
    rows: Vec<QueryRow>,
}

impl RowSink for Collected {
    fn columns(&mut self, columns: &QueryColumns) -> std::io::Result<()> {
        assert!(self.columns.is_none(), "the columns come once");
        self.columns = Some(columns.clone());
        Ok(())
    }

    fn row(&mut self, row: &QueryRow) -> std::io::Result<()> {
        assert!(self.columns.is_some(), "the columns come first");
        self.rows.push(row.clone());
        Ok(())
    }
}

/// A sink that fails on the first row.
#[derive(Default)]
struct Failing {
    rows: usize,
}

impl RowSink for Failing {
    fn columns(&mut self, _columns: &QueryColumns) -> std::io::Result<()> {
        Ok(())
    }

    fn row(&mut self, _row: &QueryRow) -> std::io::Result<()> {
        self.rows += 1;
        Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "closed",
        ))
    }
}

fn unstructured() -> Node {
    Node::new().with(
        "jcr:primaryType",
        Property::Name("nt:unstructured".to_owned()),
    )
}

/// A `rep:NodeType` node as `TypeRegistration` stores it, with the
/// properties the selector reads.
fn node_type(name: &str, supertypes: &[&str], primary_subtypes: &[&str], single: &[&str]) -> Node {
    let names = |values: &[&str]| Property::Names(values.iter().map(|v| (*v).to_owned()).collect());
    Node::new()
        .with("jcr:primaryType", Property::Name("rep:NodeType".to_owned()))
        .with("jcr:nodeTypeName", Property::Name(name.to_owned()))
        .with("jcr:isMixin", Property::Boolean(false))
        .with("rep:supertypes", names(supertypes))
        .with("rep:primarySubtypes", names(primary_subtypes))
        .with("rep:mixinSubtypes", names(&[]))
        .with("rep:namedSingleValuedProperties", names(single))
}

/// F5's content: `/content/qe/l` with three full-text documents, and a
/// `sling:Folder`-less `/content/qe/other` outside the path.
fn content() -> Node {
    let document = |text: &str, num: Option<i64>| {
        let node = unstructured()
            .with("text", Property::Text(text.to_owned()))
            .with("kind", Property::Text("x".to_owned()));
        match num {
            Some(num) => node.with("num", Property::Long(num)),
            None => node,
        }
    };
    unstructured().with_child(
        "qe",
        unstructured()
            .with_child(
                "l",
                unstructured()
                    .with_child("a", document("alpha beta", Some(2)))
                    .with_child("b", document("alpha alpha", Some(1)))
                    .with_child("c", document("gamma", None)),
            )
            .with_child("other", document("alpha", Some(3))),
    )
}

fn registry() -> Node {
    Node::new().with_child(
        "jcr:nodeTypes",
        Node::new()
            .with(
                "jcr:primaryType",
                Property::Name("rep:NodeTypes".to_owned()),
            )
            .with_child(
                "nt:base",
                node_type(
                    "nt:base",
                    &[],
                    &["nt:unstructured", "oak:QueryIndexDefinition"],
                    &["jcr:primaryType"],
                ),
            )
            .with_child(
                "nt:unstructured",
                node_type("nt:unstructured", &["nt:base"], &[], &[]),
            )
            .with_child(
                "oak:QueryIndexDefinition",
                node_type("oak:QueryIndexDefinition", &["nt:base"], &[], &[]),
            ),
    )
}

/// The full-text Lucene definition over `nt:unstructured`: an analyzed,
/// node-scope catch-all and an ordered `num`.
fn lucene() -> Node {
    let property = |extras: Vec<(&str, Property)>| {
        let mut node = unstructured();
        for (name, value) in extras {
            node = node.with(name, value);
        }
        node
    };
    let properties = unstructured()
        .with_child(
            "all",
            property(vec![
                ("name", Property::Text("^[^\\/]*$".to_owned())),
                ("isRegexp", Property::Boolean(true)),
                ("analyzed", Property::Boolean(true)),
                ("nodeScopeIndex", Property::Boolean(true)),
                ("useInExcerpt", Property::Boolean(true)),
                ("useInSpellcheck", Property::Boolean(true)),
            ]),
        )
        .with_child(
            "num",
            property(vec![
                ("name", Property::Text("num".to_owned())),
                ("propertyIndex", Property::Boolean(true)),
                ("ordered", Property::Boolean(true)),
                ("type", Property::Text("Long".to_owned())),
            ]),
        );
    definition(
        "lucene",
        vec![
            ("async", Property::Text("async".to_owned())),
            ("evaluatePathRestrictions", Property::Boolean(true)),
        ],
    )
    .with_child(
        "indexRules",
        unstructured().with_child(
            "nt:unstructured",
            unstructured().with_child("properties", properties),
        ),
    )
}

/// The store, its Lucene index built by `froe index reindex`.
fn store(directory: &TestDirectory) -> PathBuf {
    let store = directory.store();
    let root = Node::new()
        .with("jcr:primaryType", Property::Name("rep:root".to_owned()))
        .with_child("content", content())
        .with_child(
            ":async",
            Node::new().with("async", Property::Text("lane-checkpoint".to_owned())),
        )
        .with_child("jcr:system", registry())
        .with_child(
            "oak:index",
            Node::new()
                .with_child(
                    "nodetype",
                    Node::new()
                        .with(
                            "jcr:primaryType",
                            Property::Name("oak:QueryIndexDefinition".to_owned()),
                        )
                        .with("type", Property::Text("property".to_owned()))
                        .with(
                            "propertyNames",
                            Property::Names(vec!["jcr:primaryType".to_owned()]),
                        ),
                )
                .with_child("lucene", lucene()),
        );
    let pinned = Node::new()
        .with("jcr:primaryType", Property::Name("rep:root".to_owned()))
        .with_child("content", content())
        .with_child("jcr:system", registry());
    write_repository_with_checkpoints(&store, &root, &[("lane-checkpoint", pinned)]);
    reindex(&store, lucene_options(directory)).expect("the Lucene index is built");
    store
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

/// Runs `request` over the store at `path`.
fn answer(path: &Path, request: &QueryRequest) -> (Collected, Result<u64, QueryError>) {
    let repository = Repository::open(path).expect("the store opens");
    let head = repository.head();
    let mut collected = Collected::default();
    let outcome = run(&repository, &head, request, &mut collected).map(|outcome| outcome.rows);
    (collected, outcome)
}

/// The rows' paths.
fn paths(collected: &Collected) -> Vec<String> {
    collected
        .rows
        .iter()
        .map(|row| row.path.clone().expect("a single selector"))
        .collect()
}

/// A value's text, `null` for none.
fn text(value: Option<&PropertyValue>) -> String {
    match value.and_then(|value| value.values.first()) {
        None => "null".to_owned(),
        Some(Value::String(text)) => text.clone().into_lossy(),
        Some(Value::Date(text) | Value::StoredDecimal(text)) => text.clone(),
        Some(Value::Long(number)) => number.to_string(),
        Some(Value::Double(number)) => number.to_string(),
        Some(other) => format!("{other:?}"),
    }
}

/// The one `plan` value of an `EXPLAIN`.
fn plan(path: &Path, statement: &str) -> String {
    let (collected, outcome) = answer(path, &request(statement));
    assert_eq!(outcome, Ok(1), "{statement}: {outcome:?}");
    // `getValue("plan")`: the first value; the columns are the explained
    // query's own (task 1315).
    text(collected.rows[0].values[0].as_ref())
}

/// The error a statement raises.
fn failure(path: &Path, request: &QueryRequest) -> QueryError {
    let (_, outcome) = answer(path, request);
    outcome.expect_err("an exception")
}

// QL §14 #20 and QE §14 #28: a full-text constraint is answered by the
// Lucene index, under the path, in score order (`b` holds `alpha` twice).
#[test]
fn a_full_text_query_is_answered_by_the_lucene_index() {
    let directory = TestDirectory::new("query-api-full-text");
    let store = store(&directory);
    let statement = "SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, \
                     '/content/qe/l') AND CONTAINS(s.*, 'alpha')";
    let (collected, outcome) = answer(&store, &request(statement));
    assert_eq!(outcome, Ok(2), "{outcome:?}");
    assert_eq!(paths(&collected), ["/content/qe/l/b", "/content/qe/l/a"]);
    let plan = plan(&store, &format!("EXPLAIN {statement}"));
    assert!(
        plan.contains("/* lucene:lucene") && plan.contains("indexDefinition: /oak:index/lucene"),
        "the Lucene index answers: {plan}"
    );
    assert!(plan.contains("luceneQuery: +:fulltext:alpha"), "{plan}");
}

// QL §14 #20 **(C)**: the score column of a Lucene row.
#[test]
fn the_score_column_carries_the_lucene_score() {
    let directory = TestDirectory::new("query-api-score");
    let store = store(&directory);
    let (collected, outcome) = answer(
        &store,
        &request(
            "SELECT [jcr:path], [jcr:score] FROM [nt:unstructured] AS s WHERE \
             ISDESCENDANTNODE(s, '/content/qe/l') AND CONTAINS(s.*, 'alpha')",
        ),
    );
    assert_eq!(outcome, Ok(2), "{outcome:?}");
    let columns = collected.columns.expect("columns");
    assert_eq!(columns.column_names, ["jcr:path", "jcr:score"]);
    let scores: Vec<f64> = collected
        .rows
        .iter()
        .map(
            |row| match row.values[1].as_ref().map(|value| &value.values[..]) {
                Some([Value::Double(value)]) => *value,
                other => panic!("a DOUBLE score: {other:?}"),
            },
        )
        .collect();
    assert!(scores[0] > 0.0 && scores[0] >= scores[1], "{scores:?}");
}

// QE §14 #29: ordered by an indexed `num`, the Lucene index sorts; `c`
// does not match `alpha`, so the order is `b` (1) then `a` (2).
#[test]
fn an_order_by_an_ordered_property_is_sorted() {
    let directory = TestDirectory::new("query-api-order");
    let store = store(&directory);
    let statement = "SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, \
                     '/content/qe/l') AND CONTAINS(s.*, 'alpha') ORDER BY [num] DESC";
    let (collected, outcome) = answer(&store, &request(statement));
    assert_eq!(outcome, Ok(2), "{outcome:?}");
    assert_eq!(paths(&collected), ["/content/qe/l/a", "/content/qe/l/b"]);
}

// QE §14 #30: the score sort is the index's own only descending.
#[test]
fn a_score_order_is_answered_both_ways() {
    let directory = TestDirectory::new("query-api-score-order");
    let store = store(&directory);
    let base = "SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, \
                '/content/qe/l') AND CONTAINS(s.*, 'alpha') ORDER BY [jcr:score]";
    let (descending, outcome) = answer(&store, &request(&format!("{base} DESC")));
    assert_eq!(outcome, Ok(2), "{outcome:?}");
    assert_eq!(paths(&descending), ["/content/qe/l/b", "/content/qe/l/a"]);
    let (ascending, outcome) = answer(&store, &request(base));
    assert_eq!(outcome, Ok(2), "{outcome:?}");
    assert_eq!(paths(&ascending), ["/content/qe/l/a", "/content/qe/l/b"]);
}

// QE §14 #31: a property restriction both the Lucene index and traversal
// could answer is answered, whichever plan wins.
#[test]
fn a_property_restriction_under_a_path_is_answered() {
    let directory = TestDirectory::new("query-api-property");
    let store = store(&directory);
    let statement = "SELECT * FROM [nt:unstructured] AS s WHERE s.[num] = 2 AND \
                     ISDESCENDANTNODE(s, '/content/qe/l')";
    let (collected, outcome) = answer(&store, &request(statement));
    assert_eq!(outcome, Ok(1), "{outcome:?}");
    assert_eq!(paths(&collected), ["/content/qe/l/a"]);
    let plan = plan(&store, &format!("EXPLAIN {statement}"));
    assert!(plan.contains("lucene:lucene"), "{plan}");
}

// QE §14 #33: spellcheck answers virtual rows; its EXPLAIN shows `*:*`.
#[test]
fn spellcheck_answers_virtual_rows() {
    let directory = TestDirectory::new("query-api-spellcheck");
    let store = store(&directory);
    let statement =
        "SELECT [rep:spellcheck()] FROM [nt:unstructured] AS s WHERE SPELLCHECK('alpah')";
    let (collected, outcome) = answer(&store, &request(statement));
    assert_eq!(outcome, Ok(1), "{outcome:?}");
    assert_eq!(text(collected.rows[0].values[0].as_ref()), "alpha");
    let plan = plan(&store, &format!("EXPLAIN {statement}"));
    assert!(plan.contains("*:*"), "{plan}");
}

// QL §14 #21: an excerpt column is answered for each Lucene row.
#[test]
fn an_excerpt_column_is_answered() {
    let directory = TestDirectory::new("query-api-excerpt");
    let store = store(&directory);
    let (collected, outcome) = answer(
        &store,
        &request(
            "SELECT [jcr:path], [rep:excerpt] FROM [nt:unstructured] AS s WHERE \
             ISDESCENDANTNODE(s, '/content/qe/l') AND CONTAINS(s.*, 'alpha')",
        ),
    );
    assert_eq!(outcome, Ok(2), "{outcome:?}");
    let columns = collected.columns.expect("columns");
    assert_eq!(columns.column_names, ["jcr:path", "rep:excerpt"]);
    for row in &collected.rows {
        let excerpt = text(row.values[1].as_ref());
        assert!(excerpt.contains("<strong>alpha</strong>"), "{excerpt}");
    }
}

// QE §14 #34: a full-text constraint no index answers is traversed and
// evaluated by the engine.
#[test]
fn a_full_text_query_outside_the_index_is_traversed() {
    let directory = TestDirectory::new("query-api-traversed");
    let store = store(&directory);
    let statement = "SELECT * FROM [oak:QueryIndexDefinition] AS s WHERE CONTAINS(s.*, 'alpha')";
    let plan = plan(&store, &format!("EXPLAIN {statement}"));
    assert!(!plan.contains("lucene:"), "{plan}");
    let (collected, outcome) = answer(&store, &request(statement));
    assert_eq!(outcome, Ok(0), "{outcome:?}");
    assert_eq!(collected.rows, Vec::new());
}

// QL §1.2 and §13.4: an unset bind variable fails at execute; an unknown
// one at `bindValue`, unmapped.
#[test]
fn bind_names_fail_as_the_caller_sees_them() {
    let directory = TestDirectory::new("query-api-binds");
    let store = store(&directory);
    let statement = "SELECT * FROM [nt:unstructured] WHERE [kind] = $k";
    let error = failure(&store, &request(statement));
    assert!(
        error.to_string().contains("Bind variable value not set: k"),
        "{error}"
    );
    let mut unknown = request(statement);
    unknown.bindings.push((
        "z".to_owned(),
        PropertyValue::single(PropertyType::String, Value::String("x".into())),
    ));
    let error = failure(&store, &unknown);
    assert_eq!(
        error.to_string(),
        "java.lang.IllegalArgumentException: Variable name z is not a valid variable in this query"
    );
    let mut bound = request(statement);
    bound.bindings.push((
        "k".to_owned(),
        PropertyValue::single(PropertyType::String, Value::String("x".into())),
    ));
    let (collected, outcome) = answer(&store, &bound);
    assert_eq!(outcome, Ok(4), "{outcome:?}");
    assert_eq!(collected.rows.len(), 4);
    // A parse error with a binding surfaces at `bindValue`, wrapped by
    // `QueryManagerImpl.parse` as `executeQuery` wraps it.
    let mut broken = request("SELECT * FROM [nt:unstructured] WHERE");
    broken.bindings = bound.bindings.clone();
    let error = failure(&store, &broken);
    assert!(
        error
            .to_string()
            .starts_with("javax.jcr.query.InvalidQueryException: java.text.ParseException: "),
        "{error}"
    );
}

// QI §6.7, review finding F2 (task 1375): a BINARY bind value made from
// text (`ValueFactory.createValue(text, BINARY)`) is a `StringBasedBlob`
// (probed, `fixtures/query-review-1375/`), so a native query parses the
// text itself; nothing is written to a segment. `alpha` parses on the
// default field `""`, which no document has, so nothing matches.
#[test]
fn a_bound_binary_native_query_parses_its_text() {
    let directory = TestDirectory::new("query-api-native-binary");
    let store = store(&directory);
    let mut explained =
        request("EXPLAIN SELECT * FROM [nt:unstructured] AS s WHERE native(s, 'lucene', $q)");
    explained.bindings.push((
        "q".to_owned(),
        PropertyValue::single(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Bytes(b"alpha".to_vec())),
        ),
    ));
    let (collected, outcome) = answer(&store, &explained);
    assert_eq!(outcome, Ok(1), "{outcome:?}");
    let plan = text(collected.rows[0].values[0].as_ref());
    assert!(plan.contains("luceneQuery: alpha\n"), "{plan}");
    let mut executed = explained.clone();
    executed.statement = executed.statement.replacen("EXPLAIN ", "", 1);
    let (collected, outcome) = answer(&store, &executed);
    assert_eq!(outcome, Ok(0), "{outcome:?}");
    assert_eq!(collected.rows, Vec::new());
}

// Review finding F3 (task 1375): once one variable is bound, `parse()` has
// put every variable in `bindVariableMap` with `null`, and `convertMap`
// throws the helpful `NullPointerException` for an unbound one (probed,
// `fixtures/query-review-1375/`, `partial-*`); with no binding at all the
// engine's own `IllegalArgumentException` is wrapped.
#[test]
fn a_partly_bound_statement_throws_convert_map_s_null_pointer() {
    let directory = TestDirectory::new("query-api-partial-binds");
    let store = store(&directory);
    let statement = "SELECT [jcr:path] FROM [nt:base] WHERE [a] = $x AND [b] = $y";
    let bound = |names: &[&str]| {
        let mut partial = request(statement);
        for name in names {
            partial.bindings.push((
                (*name).to_owned(),
                PropertyValue::single(PropertyType::String, Value::String("1".into())),
            ));
        }
        answer(&store, &partial).1
    };
    let npe = "java.lang.NullPointerException: Cannot invoke \"javax.jcr.Value.getType()\" \
               because \"value\" is null";
    for names in [&["x"][..], &["y"][..]] {
        let error = bound(names).expect_err("an NPE");
        assert_eq!(error.to_string(), npe);
        assert_eq!(error.phase, ErrorPhase::BeforeRows);
    }
    assert_eq!(
        bound(&[]).expect_err("unbound").to_string(),
        "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: \
         Bind variable value not set: x"
    );
    assert_eq!(bound(&["x", "y"]), Ok(0));
}

// QL §1.3: a sink that fails stops the run at its first row.
#[test]
fn a_failing_sink_stops_the_run() {
    let directory = TestDirectory::new("query-api-sink");
    let store = store(&directory);
    let repository = Repository::open(&store).expect("the store opens");
    let head = repository.head();
    let mut sink = Failing::default();
    let outcome = run(
        &repository,
        &head,
        &request("SELECT * FROM [nt:unstructured]"),
        &mut sink,
    );
    let error = outcome.expect_err("the sink failed");
    assert_eq!(error.phase, ErrorPhase::WhileIterating);
    assert_eq!(sink.rows, 1);
}

// QL §1.3: a Java `null` message prints as the class alone. `new
// BigDecimal("")` throws one, before the rows, so the caller sees it as
// `InvalidQueryException(e)`, whose message is `e.toString()`.
#[test]
fn a_null_message_prints_the_class_alone() {
    let directory = TestDirectory::new("query-api-null-message");
    let store = store(&directory);
    let error = failure(
        &store,
        &request("SELECT * FROM [nt:unstructured] WHERE [num] = CAST('' AS DECIMAL)"),
    );
    assert!(error.null_message, "{error:?}");
    assert_eq!(
        error.to_string(),
        "javax.jcr.query.InvalidQueryException: java.lang.NumberFormatException"
    );
}
