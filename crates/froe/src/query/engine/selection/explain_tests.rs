//! The plan texts over fake indexes (every plan column of Oak's
//! `sql2_explain.txt`), the cost suffix and its number forms, the
//! statement column, and the measure rows — every `sql2_measure.txt`
//! case run over the prepared join tree of the parsed statement.

use std::cell::RefCell;

use super::*;
use crate::content::NodeState;
use crate::content::property::PropertyType as StoredType;
use crate::java_hash::GenericJavaHashSet;
use crate::query::indexes::property::test_support::filter;
use crate::query::language::sql2::{Dialect, ParseOptions, parse};
use crate::query::model::ast::{
    JoinCondition, Selector, Source as AstSource, Statement as AstStatement,
};
use crate::query::model::filter::PathRestriction;
use crate::query::model::index_api::{Cursor, IndexPlan, NodeTypeInfo, OrderEntry};
use crate::query::model::settings::Settings;
use crate::writer::content_edit::fixture::{Node, write, writer};
use crate::writer::memory_segments::MemorySegments;

use super::super::join::Selectors;

/// Oak's `sql2_measure.txt` (`oak-core` test resources, 1.90.0).
const SQL2_MEASURE: &str = include_str!("../../../../tests/fixtures/query/sql2_measure.txt");

/// A repository with `nt:base` and the `jcr`/`nt` namespaces.
fn store() -> (MemorySegments, crate::segment::record::RecordIdentifier) {
    let types = Node::typed("rep:NodeTypes").child(
        "nt:base",
        Node::typed("rep:NodeType")
            .prop("jcr:nodeTypeName", StoredType::Name, "nt:base")
            .boolean("jcr:isMixin", false)
            .names("rep:namedSingleValuedProperties", &["jcr:primaryType"]),
    );
    let data = Node::typed("rep:Unstructured")
        .string("http%3A%2F%2Fwww.jcp.org%2Fjcr%2F1.0", "jcr")
        .string("http%3A%2F%2Fwww.jcp.org%2Fjcr%2Fnt%2F1.0", "nt");
    let root = Node::typed("rep:root").child(
        "jcr:system",
        Node::typed("rep:system")
            .child("jcr:nodeTypes", types)
            .child(
                "rep:namespaces",
                Node::typed("rep:Unstructured").child("rep:nsdata", data),
            ),
    );
    let mut writer = writer();
    let head = write(&mut writer, &root);
    (writer.finish().expect("segments"), head)
}

struct NoTypes;

impl NodeTypeInfo for NoTypes {
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn is_mixin(&self, _: &str) -> bool {
        false
    }
    fn supertypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn primary_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn mixin_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn named_single_valued_properties(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
}

/// Runs `check` with the parsed `statement` (SQL-2) and a context over
/// the same store.
fn with_statement(statement: &str, check: impl FnOnce(AstStatement, &QueryContext<'_>)) {
    let (segments, head) = store();
    let root = NodeState::new(&segments, head);
    let settings = Settings::IMAGE;
    let units: Vec<u16> = statement.encode_utf16().collect();
    let options = ParseOptions {
        dialect: Dialect::Sql2,
        allow_literals: true,
    };
    let parsed = parse(&units, options, &root, &settings).expect("a statement");
    let cx = QueryContext {
        provider: root.provider(),
        root,
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    check(parsed, &cx);
}

/// One row of the fake traversal: a path and its `id` and `p`.
#[derive(Clone, Copy)]
struct Row {
    path: &'static str,
    id: Option<&'static str>,
    p: Option<&'static str>,
}

/// One fake selector: what `SelectorImpl` keeps.
struct Fake {
    name: String,
    node_type_name: Option<String>,
    plan: Option<Rc<SelectorExecutionPlan>>,
    /// The path the fake `createFilter(true)` gives.
    filter_path: String,
    outer_right: bool,
    /// Rows a pushed-down constraint keeps (QE §4.5).
    accept: fn(&Row) -> bool,
    cursor: Option<usize>,
    current: Option<usize>,
    scan_count: i64,
}

/// The query's selectors over `rows`, each planned at `cost` on the
/// offered index 0 (a simple index, or an advanced one).
struct Fakes {
    selectors: Vec<Fake>,
    rows: Vec<Row>,
    cost: f64,
    advanced: Option<(f64, f64, i64)>,
}

fn ast_selectors(source: &AstSource, out: &mut Vec<Selector>) {
    match source {
        AstSource::Selector(selector) => out.push(selector.clone()),
        AstSource::Join(join) => {
            ast_selectors(&join.left, out);
            ast_selectors(&join.right, out);
        }
    }
}

impl Fakes {
    fn new(source: &AstSource) -> Self {
        let mut selectors = Vec::new();
        ast_selectors(source, &mut selectors);
        Self {
            selectors: selectors
                .into_iter()
                .map(|selector| Fake {
                    name: selector.selector_name,
                    node_type_name: selector.node_type_name,
                    plan: None,
                    filter_path: "/".to_owned(),
                    outer_right: false,
                    accept: |_| true,
                    cursor: None,
                    current: None,
                    scan_count: 0,
                })
                .collect(),
            rows: Vec::new(),
            cost: 1.0,
            advanced: None,
        }
    }

    fn row(&self, name: &str) -> Option<Row> {
        let fake = self.selectors.iter().find(|fake| fake.name == name)?;
        fake.current.map(|at| self.rows[at])
    }

    fn value(&self, selector: &str, property: &str) -> Option<&'static str> {
        let row = self.row(selector)?;
        match property {
            "id" => row.id,
            "p" => row.p,
            _ => None,
        }
    }
}

impl Selectors for Fakes {
    fn name(&self, selector: usize) -> &str {
        &self.selectors[selector].name
    }

    fn prepare(&mut self, selector: usize) -> Result<Rc<SelectorExecutionPlan>, QueryError> {
        if let Some(plan) = &self.selectors[selector].plan {
            return Ok(Rc::clone(plan));
        }
        let mut index_plan = IndexPlan::new("fake".to_owned(), self.create_filter(selector)?);
        match self.advanced {
            Some((per_entry, per_execution, count)) => {
                index_plan.cost_per_entry = per_entry;
                index_plan.cost_per_execution = per_execution;
                index_plan.estimated_entry_count = count;
            }
            None => index_plan.simple_cost = Some(self.cost),
        }
        let plan = Rc::new(SelectorExecutionPlan {
            selector,
            index: ChosenIndex::Offered(0),
            plan: index_plan,
            cost: self.cost,
        });
        self.selectors[selector].plan = Some(Rc::clone(&plan));
        Ok(plan)
    }

    fn prepare_with(
        &mut self,
        selector: usize,
        plan: Rc<SelectorExecutionPlan>,
    ) -> Result<(), QueryError> {
        self.selectors[selector].plan = Some(plan);
        Ok(())
    }

    fn unprepare(&mut self, selector: usize) {
        self.selectors[selector].plan = None;
    }

    fn add_join_condition(&mut self, _: usize, _: &JoinCondition, _: bool) {}

    fn set_outer_join(&mut self, selector: usize, _: bool, right_hand_side: bool) {
        self.selectors[selector].outer_right = right_hand_side;
    }

    fn is_outer_join_right_hand_side(&self, selector: usize) -> bool {
        self.selectors[selector].outer_right
    }

    fn execute(&mut self, selector: usize) -> Result<(), QueryError> {
        let fake = &mut self.selectors[selector];
        fake.cursor = Some(0);
        fake.current = None;
        Ok(())
    }

    /// `SelectorImpl.nextInternal`: every row the cursor gives counts.
    fn next(&mut self, selector: usize) -> Result<bool, QueryError> {
        let fake = &mut self.selectors[selector];
        fake.current = None;
        while let Some(at) = fake.cursor.filter(|at| *at < self.rows.len()) {
            fake.cursor = Some(at + 1);
            fake.scan_count += 1;
            if (fake.accept)(&self.rows[at]) {
                fake.current = Some(at);
                return Ok(true);
            }
        }
        fake.cursor = None;
        Ok(false)
    }

    fn evaluate_join(&mut self, condition: &JoinCondition) -> Result<bool, QueryError> {
        let JoinCondition::Equi {
            selector1,
            property1,
            selector2,
            property2,
        } = condition
        else {
            unreachable!("the measure cases join on properties")
        };
        Ok(matches!(
            (self.value(selector1, property1), self.value(selector2, property2)),
            (Some(a), Some(b)) if a == b
        ))
    }

    fn potentially_slow(&self) -> bool {
        false
    }
}

impl PlannedSelectors for Fakes {
    fn selector_name(&self, selector: usize) -> &str {
        &self.selectors[selector].name
    }

    fn node_type_name(&self, selector: usize) -> Option<&str> {
        self.selectors[selector].node_type_name.as_deref()
    }

    fn execution_plan(&self, selector: usize) -> Option<Rc<SelectorExecutionPlan>> {
        self.selectors[selector].plan.clone()
    }

    fn create_filter(&self, selector: usize) -> Result<Filter, QueryError> {
        let fake = &self.selectors[selector];
        let mut filter = filter(PathRestriction::AllChildren, &fake.filter_path);
        fake.name.clone_into(&mut filter.selector_name);
        Ok(filter)
    }
}

/// An index that describes a plan by its selector (from a table, else
/// `path <filter path>`), and costs a simple plan at its filter path's
/// length; it logs the filters it is asked to plan.
struct FakeIndex {
    descriptions: Vec<(&'static str, &'static str)>,
    planned: RefCell<Vec<String>>,
}

impl FakeIndex {
    fn new(descriptions: &[(&'static str, &'static str)]) -> Self {
        Self {
            descriptions: descriptions.to_vec(),
            planned: RefCell::new(Vec::new()),
        }
    }
}

impl QueryIndex for FakeIndex {
    fn index_name(&self) -> &'static str {
        "fake"
    }

    fn minimum_cost(&self) -> f64 {
        0.0
    }

    fn plans(
        &self,
        filter: &Filter,
        _sort: &[OrderEntry],
        _cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        self.planned
            .borrow_mut()
            .push(filter.path.lossy().to_owned());
        let mut plan = IndexPlan::new("fake".to_owned(), filter.clone());
        #[expect(clippy::cast_precision_loss, reason = "a short test path")]
        let cost = 1.0e8 * filter.path.lossy().len() as f64;
        plan.simple_cost = Some(cost);
        Ok(vec![plan])
    }

    fn plan_description(
        &self,
        plan: &IndexPlan,
        _cx: &QueryContext<'_>,
    ) -> Result<crate::query::model::values::JavaText, QueryError> {
        let name = plan.filter.selector_name.as_str();
        Ok(self
            .descriptions
            .iter()
            .find(|(selector, _)| *selector == name)
            .map_or_else(
                || format!("path {}\n", plan.filter.path.lossy()).into(),
                |(_, text)| (*text).into(),
            ))
    }

    fn cost_info(&self, plan: &IndexPlan) -> String {
        double_to_string(plan.simple_cost.unwrap_or(f64::INFINITY))
    }

    fn query<'a>(
        &self,
        _plan: &IndexPlan,
        _cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        unreachable!("explain does not execute")
    }
}

/// The `EXPLAIN` row of `statement`, prepared over `fakes` (made by
/// `setup` from the parsed source) and `index`.
fn explain_with(statement: &str, index: &FakeIndex, setup: impl FnOnce(&mut Fakes)) -> ExplainRow {
    let mut row = None;
    with_statement(statement, |parsed, cx| {
        let AstStatement::Query(query) = parsed else {
            panic!("a query")
        };
        let (mut tree, _) = JoinTree::from_ast(&query.source);
        let mut fakes = Fakes::new(&query.source);
        setup(&mut fakes);
        tree.prepare_query(&mut fakes).expect("prepared");
        let offered: [&dyn QueryIndex; 1] = [index];
        let indexes = PlanIndexes {
            offered: &offered,
            cx,
        };
        row = Some(
            explain_query(&tree, &fakes, &indexes, query.measure, &query.statement)
                .expect("explained"),
        );
    });
    row.expect("ran")
}

/// An `EXPLAIN` case: the statement, the fake index's description per
/// selector, and the plan column.
type ExplainCase = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
);

const TRAVERSE: &str =
    "traverse \"*\" where property([nt:base].[*], 'reference') = cast('123' as reference)";

/// Every plan column of `sql2_explain.txt` (`oak-core` test resources,
/// 1.90.0; the file is marked unused, its index plans written by an older
/// Oak).
const SQL2_EXPLAIN: [ExplainCase; 12] = [
    (
        "explain select * from [nt:base] where property([*], 'REFERENCE') = CAST('123' AS REFERENCE)",
        &[("nt:base", TRAVERSE)],
        "[nt:base] as [nt:base] /* traverse \"*\" where property([nt:base].[*], 'reference') = cast('123' as reference) */",
    ),
    (
        "explain select * from [nt:base] where property(id, 'REFERENCE') = CAST('123' AS REFERENCE)",
        &[(
            "nt:base",
            "traverse \"*\" where property([nt:base].[id], 'reference') = cast('123' as reference)",
        )],
        "[nt:base] as [nt:base] /* traverse \"*\" where property([nt:base].[id], 'reference') = cast('123' as reference) */",
    ),
    (
        "explain select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [nt:base] as b on ischildnode(a, b) where name(a) = 'yes' and isdescendantnode(a, '/test') and b.[x] is not null",
        &[
            (
                "a",
                "traverse \"/test//*\" where (name([a]) = cast('yes' as string)) and (isdescendantnode([a], [/test]))",
            ),
            (
                "b",
                "traverse \"/path/from/the/join\" where [b].[x] is not null",
            ),
        ],
        "[nt:base] as [a] /* traverse \"/test//*\" where (name([a]) = cast('yes' as string)) and (isdescendantnode([a], [/test])) */ inner join [nt:base] as [b] /* traverse \"/path/from/the/join\" where [b].[x] is not null */ on ischildnode([a], [b])",
    ),
    (
        "explain select * from [nt:base] where property([*], 'REFERENCE') = CAST('123' AS REFERENCE)",
        &[(
            "nt:base",
            "prefixIndex \"ref:123\" where property([nt:base].[*], 'reference') = cast('123' as reference)",
        )],
        "[nt:base] as [nt:base] /* prefixIndex \"ref:123\" where property([nt:base].[*], 'reference') = cast('123' as reference) */",
    ),
    (
        "explain select * from [nt:base] where property(id, 'REFERENCE') = CAST('123' AS REFERENCE)",
        &[(
            "nt:base",
            "prefixIndex \"ref:123\" where property([nt:base].[id], 'reference') = cast('123' as reference)",
        )],
        "[nt:base] as [nt:base] /* prefixIndex \"ref:123\" where property([nt:base].[id], 'reference') = cast('123' as reference) */",
    ),
    (
        "explain select * from [nt:base] where id = '10'",
        &[(
            "nt:base",
            "propertyIndex \"id [10..10]\" where [nt:base].[id] = cast('10' as string)",
        )],
        "[nt:base] as [nt:base] /* propertyIndex \"id [10..10]\" where [nt:base].[id] = cast('10' as string) */",
    ),
    (
        "explain select * from [nt:base] where id > '10'",
        &[(
            "nt:base",
            "traverse \"*\" where [nt:base].[id] > cast('10' as string)",
        )],
        "[nt:base] as [nt:base] /* traverse \"*\" where [nt:base].[id] > cast('10' as string) */",
    ),
    (
        "explain select * from [nt:base] as b where ischildnode(b, '/test')",
        &[("b", "traverse \"/test/*\" where ischildnode([b], [/test])")],
        "[nt:base] as [b] /* traverse \"/test/*\" where ischildnode([b], [/test]) */",
    ),
    (
        "explain select * from [nt:base] as b where isdescendantnode(b, '/test')",
        &[(
            "b",
            "traverse \"/test//*\" where isdescendantnode([b], [/test])",
        )],
        "[nt:base] as [b] /* traverse \"/test//*\" where isdescendantnode([b], [/test]) */",
    ),
    (
        "explain select * from [nt:base] as p inner join [nt:base] as c on p.id = c.p",
        &[
            ("p", "traverse \"*\" where [p].[id] is not null"),
            ("c", "traverse \"*\" where [c].[p] is not null"),
        ],
        "[nt:base] as [p] /* traverse \"*\" where [p].[id] is not null */ inner join [nt:base] as [c] /* traverse \"*\" where [c].[p] is not null */ on [p].[id] = [c].[p]",
    ),
    (
        "explain select * from [nt:base] as p inner join [nt:base] as p2 on issamenode(p2, p) where p.[jcr:path] = '/parents'",
        &[
            (
                "p",
                "traverse \"*\" where [p].[jcr:path] = cast('/parents' as string)",
            ),
            ("p2", "traverse \"/path/from/the/join/selector\""),
        ],
        "[nt:base] as [p] /* traverse \"*\" where [p].[jcr:path] = cast('/parents' as string) */ inner join [nt:base] as [p2] /* traverse \"/path/from/the/join/selector\" */ on issamenode([p2], [p], [.])",
    ),
    (
        "explain select * from [nt:base] where id = 1 order by id",
        &[(
            "nt:base",
            "traverse \"*\" where [nt:base].[id] = cast('1' as long)",
        )],
        "[nt:base] as [nt:base] /* traverse \"*\" where [nt:base].[id] = cast('1' as long) */",
    ),
];

/// [`SQL2_EXPLAIN`] over the fake index: the selector texts, the join
/// order and type and the join conditions, each index plan the fake's.
#[test]
fn sql2_explain_plan_columns() {
    for (statement, descriptions, expected) in SQL2_EXPLAIN {
        let index = FakeIndex::new(descriptions);
        let row = explain_with(statement, &index, |_| {});
        assert_eq!(row.plan, expected, "{statement}");
        assert_eq!(row.statement, &statement["explain ".len()..], "{statement}");
    }
}

/// A right outer join is explained as the left outer join `prepare`
/// made of it (QE §8.1); a join's cost is its text and both sides'.
#[test]
fn outer_join_plan_and_cost() {
    let index = FakeIndex::new(&[]);
    let row = explain_with(
        "explain measure select * from [nt:base] as c right outer join [nt:base] as p on p.id = c.p",
        &index,
        |fakes| fakes.selectors[0].filter_path = "/c".to_owned(),
    );
    assert_eq!(
        row.plan,
        "[nt:base] as [p] /* path /\n */ left outer join [nt:base] as [c] /* path /c\n */ \
         on [p].[id] = [c].[p] cost: { [nt:base] as [p] left outer join [nt:base] as [c] \
         on [p].[id] = [c].[p]{ \"p\": 1.0E8, \"c\": 2.0E8 } }"
    );
    assert_eq!(
        row.statement,
        "measure select * from [nt:base] as c right outer join [nt:base] as p on p.id = c.p"
    );
}

/// QL §12.5's observation in the image: an advanced plan's cost is its
/// own figures, the count a `long`; its description is the kept plan's.
#[test]
fn advanced_cost_info() {
    let index = FakeIndex::new(&[("s", "lucene:test(/oak:index/test)\n")]);
    let row = explain_with(
        "EXPLAIN MEASURE SELECT * FROM [nt:base] AS s",
        &index,
        |fakes| fakes.advanced = Some((1.0, 1.0, 67)),
    );
    assert_eq!(
        row.plan,
        "[nt:base] as [s] /* lucene:test(/oak:index/test)\n */ \
         cost: { \"s\": { perEntry: 1.0, perExecution: 1.0, count: 67 } }"
    );
    assert_eq!(row.statement, "MEASURE SELECT * FROM [nt:base] AS s");
    // Only the planning asked the index: an advanced plan is kept.
    assert_eq!(index.planned.borrow().len(), 0);
    let row = explain_with(
        "explain measure select * from [nt:base] as s",
        &index,
        |fakes| {
            fakes.advanced = Some((0.5, 100_000.0, -1));
        },
    );
    assert!(
        row.plan
            .lossy()
            .ends_with("cost: { \"s\": { perEntry: 0.5, perExecution: 100000.0, count: -1 } }")
    );
}

/// A simple index describes and costs `createFilter(true)` made at
/// `EXPLAIN` time, not the filter it was chosen for.
#[test]
fn simple_index_uses_the_fresh_filter() {
    let index = FakeIndex::new(&[]);
    let mut fresh = None;
    with_statement(
        "explain measure select * from [nt:base] as a",
        |parsed, cx| {
            let AstStatement::Query(query) = parsed else {
                panic!("a query")
            };
            let (mut tree, _) = JoinTree::from_ast(&query.source);
            let mut fakes = Fakes::new(&query.source);
            tree.prepare_query(&mut fakes).expect("prepared");
            fakes.selectors[0].filter_path = "/content/x".to_owned();
            let offered: [&dyn QueryIndex; 1] = [&index];
            let indexes = PlanIndexes {
                offered: &offered,
                cx,
            };
            fresh = Some(explain_query(
                &tree,
                &fakes,
                &indexes,
                true,
                &query.statement,
            ));
        },
    );
    let row = fresh.expect("ran").expect("explained");
    assert_eq!(
        row.plan,
        "[nt:base] as [a] /* path /content/x\n */ cost: { \"a\": 1.0E9 }"
    );
    assert_eq!(*index.planned.borrow(), ["/content/x", "/content/x"]);
}

/// Before a plan: `no-index`, and an empty cost; names quoted.
#[test]
fn unprepared_selector_and_quoting() {
    with_statement("select * from [nt:base] as [a]]\"b]", |parsed, cx| {
        let AstStatement::Query(query) = parsed else {
            panic!("a query")
        };
        let (tree, _) = JoinTree::from_ast(&query.source);
        let fakes = Fakes::new(&query.source);
        let index = FakeIndex::new(&[]);
        let offered: [&dyn QueryIndex; 1] = [&index];
        let indexes = PlanIndexes {
            offered: &offered,
            cx,
        };
        let row = explain_query(&tree, &fakes, &indexes, true, &query.statement).unwrap();
        assert_eq!(
            row.plan,
            "[nt:base] as [a]]\"b] /* no-index\n */ cost: { \"a]\"\"b\":  }"
        );
        assert_eq!(row.statement, query.statement);
    });
}

/// QE §10.2: `union [all ]`, no cost, the left statement.
#[test]
fn union_plan_and_statement() {
    let plan = union_plan(
        &union_plan(&"A".into(), false, &"B".into()),
        true,
        &"C".into(),
    );
    assert_eq!(plan, "A union B union all C");
    let row = explain_union(
        plan,
        &crate::java_text::JavaText::from("explain measure select a from [x]"),
    )
    .unwrap();
    assert_eq!(row.plan, "A union B union all C");
    assert_eq!(row.statement, "measure select a from [x]");
    assert_eq!(
        row.values(),
        [
            Some(string_value("A union B union all C")),
            Some(string_value("measure select a from [x]")),
        ]
    );
}

/// `replaceFirst("(?i)\\bexplain\\s+", "")`: case-insensitive, at a
/// word boundary, with at least one whitespace after, first match only
/// (inside a literal too).
#[test]
fn explained_statements() {
    let long = format!("explain{}select", " ".repeat(100_000));
    let cases = [
        ("explain select * from [nt:base]", "select * from [nt:base]"),
        ("EXPLAIN MEASURE SELECT a", "MEASURE SELECT a"),
        ("ExPlAiN\t\n\u{b}\u{c}\r select", "select"),
        ("select * from [explain]", "select * from [explain]"),
        ("myexplain select", "myexplain select"),
        ("myexplain select [explain x]", "myexplain select [x]"),
        (
            "select 'explain  me', 'explain x'",
            "select 'me', 'explain x'",
        ),
        ("_explain x", "_explain x"),
        ("3explain x", "3explain x"),
        ("\u{e9}explain x", "\u{e9}x"),
        ("explain\u{a0}select", "explain\u{a0}select"),
        (long.as_str(), "select"),
    ];
    for (statement, expected) in cases {
        assert_eq!(
            explained_statement(&crate::java_text::JavaText::from(statement)).unwrap(),
            expected,
            "{statement:?}"
        );
    }
}

/// The `MEASURE` rows: `query` first, then `HashMap` order of the
/// names; a union adds the counts per name and the read counts.
#[test]
fn measure_rows_and_union() {
    let text = |measure: &Measure| -> Vec<String> {
        measure
            .rows()
            .iter()
            .map(|row| format!("{}, {}", row.selector, row.scan_count))
            .collect()
    };
    // "c" hashes to slot 3 and "p" to slot 0 of 16.
    let left = Measure::query(3, [("c", 30), ("p", 10)]);
    assert_eq!(text(&left), ["query, 3", "p, 10", "c, 30"]);
    let right = Measure::query(2, [("a", 5), ("p", 7)]);
    let union = Measure::union(&left, &right);
    assert_eq!(text(&union), ["query, 5", "p, 17", "a, 5", "c, 30"]);
    let wrapped = Measure::union(
        &Measure::query(i64::MAX, [("s", i64::MAX)]),
        &Measure::query(1, [("s", 1)]),
    );
    assert_eq!(
        text(&wrapped),
        [format!("query, {}", i64::MIN), format!("s, {}", i64::MIN)]
    );
    assert_eq!(
        left.rows()[1].values(),
        [
            Some(string_value("p")),
            Some(PropertyValue::single(PropertyType::Long, Value::Long(10))),
        ]
    );
}

/// The fixture's tree: the traversal of `/testRoot//*`, which starts
/// with `/testRoot` itself (QE §6.1).
const TEST_ROOT: [Row; 10] = [
    Row {
        path: "/testRoot",
        id: None,
        p: None,
    },
    Row {
        path: "/testRoot/parents",
        id: None,
        p: None,
    },
    Row {
        path: "/testRoot/parents/p0",
        id: Some("0"),
        p: None,
    },
    Row {
        path: "/testRoot/parents/p1",
        id: Some("1"),
        p: None,
    },
    Row {
        path: "/testRoot/parents/p2",
        id: Some("2"),
        p: None,
    },
    Row {
        path: "/testRoot/children",
        id: None,
        p: None,
    },
    Row {
        path: "/testRoot/children/c1",
        id: None,
        p: Some("1"),
    },
    Row {
        path: "/testRoot/children/c2",
        id: None,
        p: Some("1"),
    },
    Row {
        path: "/testRoot/children/c3",
        id: None,
        p: Some("2"),
    },
    Row {
        path: "/testRoot/children/c4",
        id: None,
        p: Some("3"),
    },
];

/// The fixture's cases: `measure` statements and their sorted rows
/// (`AbstractQueryTest` sorts a result without `order by`), and the
/// `explain` statement whose parse fails.
fn fixture_cases() -> Vec<(String, Vec<String>)> {
    let mut cases = Vec::new();
    let mut lines = SQL2_MEASURE.lines().peekable();
    while let Some(line) = lines.next() {
        if !(line.starts_with("measure") || line.starts_with("explain")) {
            continue;
        }
        let mut statement = line.to_owned();
        while let Some(more) = lines.next_if(|next| next.starts_with(' ')) {
            statement.push('\n');
            statement.push_str(more);
        }
        let expected = lines
            .by_ref()
            .take_while(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        cases.push((statement, expected));
    }
    cases
}

/// Every case of `sql2_measure.txt`. Each statement is parsed and its
/// join tree prepared and run over fake selectors: a traversal of the
/// fixture's ten nodes, `p` keeping the rows with an `id` (the
/// `p.id is not null` Oak pushes down — from the equi-join condition,
/// or from the `WHERE` of an outer join's left side) and both keeping
/// `/testRoot`'s descendants; the rows of the join that pass the
/// `WHERE` are the read count.
#[test]
fn sql2_measure_cases() {
    let cases = fixture_cases();
    assert_eq!(cases.len(), 11);
    for (statement, expected) in cases {
        if statement.starts_with("explain") {
            let (segments, head) = store();
            let root = NodeState::new(&segments, head);
            let units: Vec<u16> = statement.encode_utf16().collect();
            let options = ParseOptions {
                dialect: Dialect::Sql2,
                allow_literals: true,
            };
            let error = parse(&units, options, &root, &Settings::IMAGE).unwrap_err();
            assert_eq!(
                [format!("{}: {}", error.java_class, error.message.lossy())],
                expected.as_slice()
            );
            continue;
        }
        let mut lines = measure_lines(&statement);
        lines.sort();
        assert_eq!(lines, expected, "{statement}");
    }
}

/// The `MEASURE` rows of one fixture statement, as `name, count`.
fn measure_lines(statement: &str) -> Vec<String> {
    let mut out = Vec::new();
    with_statement(statement, |parsed, _cx| {
        let AstStatement::Query(query) = parsed else {
            panic!("a query")
        };
        assert!(query.measure && !query.explain);
        let (mut tree, names) = JoinTree::from_ast(&query.source);
        let mut fakes = Fakes::new(&query.source);
        fakes.rows = TEST_ROOT.to_vec();
        for fake in &mut fakes.selectors {
            fake.accept = if fake.name == "p" {
                |row| row.path.starts_with("/testRoot/") && row.id.is_some()
            } else {
                |row| row.path.starts_with("/testRoot/")
            };
        }
        tree.prepare_query(&mut fakes).expect("prepared");
        tree.execute(tree.root, &mut fakes).expect("executed");
        // The WHERE: both sides present (`isdescendantnode` of a null
        // side is false), and the case's test of `c.p`.
        let c_p = if statement.contains("c.p is null") {
            Some(false)
        } else if statement.contains("c.p is not null") {
            Some(true)
        } else {
            None
        };
        let mut read_count = 0;
        while tree.next(tree.root, &mut fakes).expect("a row") {
            let (Some(_), Some(c)) = (fakes.row("p"), fakes.row("c")) else {
                continue;
            };
            if c_p.is_none_or(|present| c.p.is_some() == present) {
                read_count += 1;
            }
        }
        let counts: Vec<(&str, i64)> = names
            .iter()
            .zip(&fakes.selectors)
            .map(|(name, fake)| (name.as_str(), fake.scan_count))
            .collect();
        let measure = Measure::query(read_count, counts);
        let rows = measure.rows();
        assert_eq!(rows[0].selector, MEASURE_QUERY_ROW);
        assert_eq!(
            rows.iter()
                .skip(1)
                .map(|row| row.selector.as_str())
                .collect::<Vec<_>>(),
            ["p", "c"],
            "HashMap order"
        );
        out = rows
            .iter()
            .map(|row| format!("{}, {}", row.selector, row.scan_count))
            .collect();
    });
    out
}
