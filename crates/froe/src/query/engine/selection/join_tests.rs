//! The source tree over fake selectors: the greedy order and its ties
//! (QE §3.2), outer joins and the right-outer rewrite (QE §8.1), the mixed
//! shapes of QE §8.4, and the nested loops (QE §14 #35–#37).

use super::*;
use crate::java_hash::GenericJavaHashSet;
use crate::query::indexes::property::test_support::filter;
use crate::query::model::ast::{Join, Operator, Selector};
use crate::query::model::filter::PathRestriction;
use crate::query::model::index_api::IndexPlan;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};

use super::super::ChosenIndex;

/// One fake selector: its costs, rows and the state Oak's `SelectorImpl`
/// keeps.
#[derive(Default)]
struct Fake {
    name: String,
    /// The cost alone.
    cost: f64,
    /// The cost with a join condition for this selector whose other side
    /// is prepared (the placeholder restriction of QE §8.2).
    joined: f64,
    /// Whether a plan of this selector leaves the query potentially slow.
    slow: bool,
    /// The paths its index returns, in order.
    rows: Vec<&'static str>,
    plan: Option<Rc<SelectorExecutionPlan>>,
    join_condition: Option<JoinCondition>,
    all_conditions: Vec<JoinCondition>,
    outer: (bool, bool),
    cursor: Option<usize>,
    current: Option<&'static str>,
}

/// Fake selectors over paths, logging every call the tree makes.
struct Fakes {
    selectors: Vec<Fake>,
    log: Vec<String>,
    slow: bool,
}

fn fake(name: &str, cost: f64, joined: f64, rows: &[&'static str]) -> Fake {
    Fake {
        name: name.to_owned(),
        cost,
        joined,
        rows: rows.to_vec(),
        ..Fake::default()
    }
}

impl Fakes {
    fn new(selectors: Vec<Fake>) -> Self {
        Self {
            selectors,
            log: Vec::new(),
            slow: false,
        }
    }

    fn number(&self, name: &str) -> usize {
        self.selectors
            .iter()
            .position(|fake| fake.name == name)
            .expect("a selector")
    }

    fn path(&self, name: &str) -> Option<&'static str> {
        self.selectors[self.number(name)].current
    }

    /// The condition over the current rows (`ischildnode`, `issamenode`
    /// with `.`; an outer join's null side fails it).
    fn holds(&self, condition: &JoinCondition) -> bool {
        match condition {
            JoinCondition::ChildNode { child, parent } => {
                match (self.path(child), self.path(parent)) {
                    (Some(child), Some(parent)) => {
                        child.rsplit_once('/').is_some_and(|(at, _)| at == parent)
                    }
                    _ => false,
                }
            }
            JoinCondition::SameNode {
                selector1,
                selector2,
                ..
            } => self.path(selector1).is_some() && self.path(selector1) == self.path(selector2),
            _ => unreachable!("the fakes join on paths"),
        }
    }

    fn other_side_prepared(&self, selector: usize) -> bool {
        self.selectors[selector]
            .join_condition
            .as_ref()
            .is_some_and(|condition| {
                let (a, b) = names(condition);
                let me = &self.selectors[selector].name;
                let other = if a == me { b } else { a };
                self.selectors[self.number(other)].plan.is_some()
            })
    }

    /// The rows of the tree: each selector's current path, per row.
    fn rows(&mut self, tree: &mut JoinTree) -> Vec<Vec<Option<&'static str>>> {
        tree.execute(tree.root, self).expect("executed");
        let mut rows = Vec::new();
        while tree.next(tree.root, self).expect("a row") {
            rows.push(self.selectors.iter().map(|fake| fake.current).collect());
        }
        rows
    }
}

fn names(condition: &JoinCondition) -> (&str, &str) {
    match condition {
        JoinCondition::ChildNode { child, parent } => (child, parent),
        JoinCondition::SameNode {
            selector1,
            selector2,
            ..
        }
        | JoinCondition::Equi {
            selector1,
            selector2,
            ..
        } => (selector1, selector2),
        JoinCondition::DescendantNode {
            descendant,
            ancestor,
        } => (descendant, ancestor),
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
        let joined = self.other_side_prepared(selector);
        let fake = &mut self.selectors[selector];
        let cost = if joined { fake.joined } else { fake.cost };
        self.log.push(format!("plan {} {cost}", fake.name));
        self.slow = fake.slow;
        let plan = Rc::new(SelectorExecutionPlan {
            selector,
            index: ChosenIndex::Traversal,
            plan: IndexPlan::new(
                "traverse".to_owned(),
                filter(PathRestriction::NoRestriction, "/"),
            ),
            cost,
        });
        fake.plan = Some(Rc::clone(&plan));
        Ok(plan)
    }

    fn prepare_with(
        &mut self,
        selector: usize,
        plan: Rc<SelectorExecutionPlan>,
    ) -> Result<(), QueryError> {
        let fake = &mut self.selectors[selector];
        self.log.push(format!("keep {} {}", fake.name, plan.cost));
        fake.plan = Some(plan);
        Ok(())
    }

    fn unprepare(&mut self, selector: usize) {
        let fake = &mut self.selectors[selector];
        self.log.push(format!("unprepare {}", fake.name));
        fake.plan = None;
        fake.join_condition = None;
        fake.all_conditions.clear();
    }

    fn add_join_condition(
        &mut self,
        selector: usize,
        condition: &JoinCondition,
        for_this_selector: bool,
    ) {
        let fake = &mut self.selectors[selector];
        if for_this_selector {
            fake.join_condition = Some(condition.clone());
        }
        fake.all_conditions.push(condition.clone());
    }

    fn set_outer_join(&mut self, selector: usize, left_hand_side: bool, right_hand_side: bool) {
        let fake = &mut self.selectors[selector];
        self.log.push(format!(
            "outer {} {left_hand_side} {right_hand_side}",
            fake.name
        ));
        fake.outer = (left_hand_side, right_hand_side);
    }

    fn is_outer_join_right_hand_side(&self, selector: usize) -> bool {
        self.selectors[selector].outer.1
    }

    fn execute(&mut self, selector: usize) -> Result<(), QueryError> {
        let fake = &mut self.selectors[selector];
        self.log.push(format!("execute {}", fake.name));
        fake.cursor = Some(0);
        fake.current = None;
        Ok(())
    }

    /// `SelectorImpl.next()`: the next row its own join condition accepts.
    fn next(&mut self, selector: usize) -> Result<bool, QueryError> {
        loop {
            let fake = &mut self.selectors[selector];
            let Some(at) = fake.cursor else {
                return Ok(false);
            };
            let Some(&path) = fake.rows.get(at) else {
                fake.cursor = None;
                fake.current = None;
                return Ok(false);
            };
            fake.cursor = Some(at + 1);
            fake.current = Some(path);
            let condition = fake.join_condition.clone();
            if condition.is_none_or(|condition| self.holds(&condition)) {
                return Ok(true);
            }
        }
    }

    fn evaluate_join(&mut self, condition: &JoinCondition) -> Result<bool, QueryError> {
        Ok(self.holds(condition))
    }

    fn potentially_slow(&self) -> bool {
        self.slow
    }
}

fn selector(name: &str) -> AstSource {
    AstSource::Selector(Selector {
        node_type: "nt:base".to_owned(),
        node_type_name: Some("nt:base".to_owned()),
        is_mixin: false,
        selector_name: name.to_owned(),
        matches_all_types: true,
        supertypes: GenericJavaHashSet::new(),
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
    })
}

fn join(
    left: AstSource,
    right: AstSource,
    join_type: JoinType,
    condition: JoinCondition,
) -> AstSource {
    AstSource::Join(Box::new(Join {
        left,
        right,
        join_type,
        condition,
    }))
}

fn child_of(child: &str, parent: &str) -> JoinCondition {
    JoinCondition::ChildNode {
        child: child.to_owned(),
        parent: parent.to_owned(),
    }
}

fn same(selector1: &str, selector2: &str) -> JoinCondition {
    JoinCondition::SameNode {
        selector1: selector1.to_owned(),
        selector2: selector2.to_owned(),
        selector2_path: ".".to_owned(),
    }
}

/// The source as text: selectors by name, joins as `(left type right)`.
fn shape(tree: &JoinTree, fakes: &Fakes, source: Source) -> String {
    match source {
        Source::Selector(selector) => fakes.selectors[selector].name.clone(),
        Source::Join(join) => {
            let node = &tree.joins[join];
            let join_type = match node.join_type {
                JoinType::Inner => "inner",
                JoinType::LeftOuter => "left",
                JoinType::RightOuter => "right",
            };
            format!(
                "({} {join_type} {})",
                shape(tree, fakes, node.left),
                shape(tree, fakes, node.right)
            )
        }
    }
}

/// The tree of `source` and fakes in its selector order.
fn tree_of(source: &AstSource, mut fakes: Vec<Fake>) -> (JoinTree, Fakes) {
    let (tree, names) = JoinTree::from_ast(source);
    fakes.sort_by_key(|fake| names.iter().position(|name| *name == fake.name));
    assert_eq!(
        names,
        fakes
            .iter()
            .map(|fake| fake.name.clone())
            .collect::<Vec<_>>()
    );
    (tree, Fakes::new(fakes))
}

// QE §14 #35: `a` restricted to one node (cost 1) goes first, whatever
// the statement's order; the right side pays twice (`left + 2 × right`).
#[test]
fn the_greedy_order_starts_with_the_cheapest_source() {
    for (written, statement) in [
        join(
            selector("a"),
            selector("b"),
            JoinType::Inner,
            child_of("b", "a"),
        ),
        join(
            selector("b"),
            selector("a"),
            JoinType::Inner,
            child_of("b", "a"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let (mut tree, mut fakes) = tree_of(
            &statement,
            vec![fake("a", 1.0, 1.0, &[]), fake("b", 2000.0, 2000.0, &[])],
        );
        let prepared = tree.prepare_query(&mut fakes).expect("prepared");
        assert_eq!(prepared.cost.to_bits(), 4001.0_f64.to_bits());
        assert_eq!(shape(&tree, &fakes, tree.root), "(a inner b)");
        let log = fakes.log.clone();
        // The statement order only changes the first step's trial order.
        if written == 1 {
            assert_eq!(
                &log[..4],
                ["plan b 2000", "unprepare b", "plan a 1", "unprepare a"]
            );
            continue;
        }
        assert_eq!(
            log,
            [
                "plan a 1",
                "unprepare a",
                "plan b 2000",
                "unprepare b",
                "keep a 1",
                "plan b 2000",
                "unprepare a",
                "unprepare b",
                "keep a 1",
                "keep b 2000",
            ]
        );
        // Prepared once: a second call answers the same.
        assert_eq!(tree.prepare_query(&mut fakes).expect("again"), prepared);
        assert_eq!(fakes.log.len(), 10);
    }
}

// QE §3.2, §5.4: equal costs keep the earlier source; a trial is made
// only with a condition the new source makes evaluable, and the costs of
// trials depend on what is prepared at the time.
#[test]
fn ties_keep_the_earlier_source_and_unlinked_sources_wait() {
    let statement = join(
        selector("a"),
        selector("b"),
        JoinType::Inner,
        child_of("b", "a"),
    );
    let (mut tree, mut fakes) = tree_of(
        &statement,
        vec![fake("a", 7.0, 7.0, &[]), fake("b", 7.0, 3.0, &[])],
    );
    tree.prepare_query(&mut fakes).expect("prepared");
    assert_eq!(shape(&tree, &fakes, tree.root), "(a inner b)");

    // a–b and c–b: `b` (1) first; then `b⋈c` (1 + 2 × 5) beats `b⋈a`
    // (1 + 2 × 10); `a` joins last on its condition with `b`.
    let statement = join(
        join(
            selector("a"),
            selector("b"),
            JoinType::Inner,
            child_of("b", "a"),
        ),
        selector("c"),
        JoinType::Inner,
        child_of("c", "b"),
    );
    let (mut tree, mut fakes) = tree_of(
        &statement,
        vec![
            fake("a", 10.0, 10.0, &[]),
            fake("b", 1.0, 1.0, &[]),
            fake("c", 5.0, 5.0, &[]),
        ],
    );
    let prepared = tree.prepare_query(&mut fakes).expect("prepared");
    assert_eq!(shape(&tree, &fakes, tree.root), "((b inner c) inner a)");
    // (1 + 2 × 5) + 2 × 10.
    assert_eq!(prepared.cost.to_bits(), 31.0_f64.to_bits());
    let Source::Join(top) = tree.root else {
        panic!("a join")
    };
    assert_eq!(tree.joins[top].condition, child_of("b", "a"));

    // `a` linked only to `c`: no trial `b⋈a` in the second step.
    let statement = join(
        join(
            selector("a"),
            selector("b"),
            JoinType::Inner,
            child_of("c", "a"),
        ),
        selector("c"),
        JoinType::Inner,
        child_of("c", "b"),
    );
    let (mut tree, mut fakes) = tree_of(
        &statement,
        vec![
            fake("a", 1.0, 1.0, &[]),
            fake("b", 9.0, 9.0, &[]),
            fake("c", 9.0, 9.0, &[]),
        ],
    );
    tree.prepare_query(&mut fakes).expect("prepared");
    assert_eq!(shape(&tree, &fakes, tree.root), "((a inner c) inner b)");
}

// QE §5.5: a join is potentially slow only when every trial was.
#[test]
fn a_join_is_slow_only_when_every_order_is() {
    let statement = join(
        selector("a"),
        selector("b"),
        JoinType::Inner,
        child_of("b", "a"),
    );
    for (slow_a, slow_b, expected) in [(true, true, true), (true, false, false)] {
        let mut a = fake("a", 1.0, 1.0, &[]);
        a.slow = slow_a;
        let mut b = fake("b", 2.0, 2.0, &[]);
        b.slow = slow_b;
        let (mut tree, mut fakes) = tree_of(&statement, vec![a, b]);
        let prepared = tree.prepare_query(&mut fakes).expect("prepared");
        assert_eq!(prepared.potentially_slow, expected);
    }
}

// QE §14 #36: an outer join is not reordered; its right side's plan is
// the last made, so it decides whether the query is slow; a left row
// without a match gives one row with the right side null.
#[test]
fn left_outer_joins_keep_their_order_and_give_null_rows() {
    let statement = join(
        selector("a"),
        selector("b"),
        JoinType::LeftOuter,
        child_of("b", "a"),
    );
    let mut a = fake("a", 50.0, 50.0, &["/p/n1", "/p/n2", "/p/n3"]);
    a.slow = true;
    let b = fake("b", 1.0, 1.0, &["/p/n3/x", "/p/n1/y", "/p/n1/z"]);
    let (mut tree, mut fakes) = tree_of(&statement, vec![a, b]);
    let prepared = tree.prepare_query(&mut fakes).expect("prepared");
    assert_eq!(prepared.cost.to_bits(), 52.0_f64.to_bits());
    assert!(!prepared.potentially_slow);
    assert_eq!(shape(&tree, &fakes, tree.root), "(a left b)");
    assert_eq!(
        fakes.log,
        [
            "outer a true false",
            "outer b false true",
            "plan a 50",
            "plan b 1"
        ]
    );
    fakes.log.clear();
    assert_eq!(
        fakes.rows(&mut tree),
        [
            [Some("/p/n1"), Some("/p/n1/y")],
            [Some("/p/n1"), Some("/p/n1/z")],
            [Some("/p/n2"), None],
            [Some("/p/n3"), Some("/p/n3/x")],
        ]
    );
    // The right side runs again for every left row.
    let executed = fakes.log.iter().filter(|line| *line == "execute b").count();
    assert_eq!(executed, 3);
    // Exhausted: no more rows.
    assert!(!tree.next(tree.root, &mut fakes).expect("end"));
}

// QE §14 #37: `RIGHT OUTER JOIN` becomes a left outer join with the
// sides swapped when prepared; before that its inner side is the right.
#[test]
fn right_outer_joins_are_rewritten_with_their_sides_swapped() {
    let statement = join(
        selector("a"),
        selector("b"),
        JoinType::RightOuter,
        child_of("b", "a"),
    );
    let (mut tree, mut fakes) = tree_of(
        &statement,
        vec![
            fake("a", 3.0, 3.0, &["/p/n1"]),
            fake("b", 1.0, 1.0, &["/p/n1/x", "/q/y"]),
        ],
    );
    assert_eq!(tree.inner_join_selectors(tree.root), [1]);
    assert_eq!(shape(&tree, &fakes, tree.root), "(a right b)");
    let prepared = tree.prepare_query(&mut fakes).expect("prepared");
    assert_eq!(shape(&tree, &fakes, tree.root), "(b left a)");
    assert_eq!(prepared.cost.to_bits(), 7.0_f64.to_bits());
    assert_eq!(
        &fakes.log[..2],
        ["outer b true false", "outer a false true"]
    );
    assert_eq!(
        fakes.rows(&mut tree),
        [[Some("/p/n1"), Some("/p/n1/x")], [None, Some("/q/y")]]
    );
}

// QE §8.1: inner rows in left order, then right order within a left row.
#[test]
fn inner_joins_loop_over_the_right_side_per_left_row() {
    let statement = join(
        selector("a"),
        selector("b"),
        JoinType::Inner,
        child_of("b", "a"),
    );
    let (mut tree, mut fakes) = tree_of(
        &statement,
        vec![
            fake("a", 1.0, 1.0, &["/t/a", "/t/b", "/t/c"]),
            fake("b", 5.0, 5.0, &["/t/a/x", "/t/b/y", "/t/a/z"]),
        ],
    );
    tree.prepare_query(&mut fakes).expect("prepared");
    assert_eq!(
        fakes.rows(&mut tree),
        [
            [Some("/t/a"), Some("/t/a/x")],
            [Some("/t/a"), Some("/t/a/z")],
            [Some("/t/b"), Some("/t/b/y")],
        ]
    );
}

// QE §8.4, first shape: `a LEFT OUTER JOIN b … INNER JOIN c ON
// issamenode(c, a)` joins `a` and `c` only; `b` is dropped and reads null.
#[test]
fn an_inner_join_over_an_outer_join_drops_its_right_side() {
    let statement = join(
        join(
            selector("a"),
            selector("b"),
            JoinType::LeftOuter,
            child_of("b", "a"),
        ),
        selector("c"),
        JoinType::Inner,
        same("c", "a"),
    );
    let (mut tree, mut fakes) = tree_of(
        &statement,
        vec![
            fake("a", 2.0, 2.0, &["/x", "/y"]),
            fake("b", 1.0, 1.0, &["/x/1"]),
            fake("c", 3.0, 3.0, &["/y", "/x"]),
        ],
    );
    assert_eq!(tree.inner_join_selectors(tree.root), [0, 2]);
    assert_eq!(tree.inner_join_conditions(tree.root), [same("c", "a")]);
    tree.prepare_query(&mut fakes).expect("prepared");
    assert_eq!(shape(&tree, &fakes, tree.root), "(a inner c)");
    assert!(!fakes.log.iter().any(|line| line.contains(" b")));
    assert_eq!(
        fakes.rows(&mut tree),
        [
            [Some("/x"), None, Some("/x")],
            [Some("/y"), None, Some("/y")]
        ]
    );
}

// QE §8.4, second shape: `a INNER JOIN b … LEFT OUTER JOIN c …` has no
// condition for the greedy order, and Oak's prepare throws its NPE.
#[test]
fn an_outer_join_over_an_inner_join_throws_oaks_npe() {
    let statement = join(
        join(
            selector("a"),
            selector("b"),
            JoinType::Inner,
            child_of("b", "a"),
        ),
        selector("c"),
        JoinType::LeftOuter,
        child_of("c", "b"),
    );
    let (mut tree, mut fakes) = tree_of(
        &statement,
        vec![
            fake("a", 1.0, 1.0, &[]),
            fake("b", 1.0, 1.0, &[]),
            fake("c", 1.0, 1.0, &[]),
        ],
    );
    let error = tree.prepare_query(&mut fakes).expect_err("throws");
    assert_eq!(error.java_class, NULL_POINTER);
    assert_eq!(
        error.message,
        "Cannot invoke \"org.apache.jackrabbit.oak.query.ast.SourceImpl.prepare(\
         org.apache.jackrabbit.oak.query.plan.ExecutionPlan)\" because \"best\" is null"
    );
}

// A single selector: prepared as it is.
#[test]
fn a_single_selector_is_prepared_alone() {
    let (mut tree, mut fakes) = tree_of(&selector("s"), vec![fake("s", 4.0, 4.0, &["/a", "/b"])]);
    fakes.selectors[0].slow = true;
    let prepared = tree.prepare_query(&mut fakes).expect("prepared");
    assert_eq!(prepared.cost.to_bits(), 4.0_f64.to_bits());
    assert!(prepared.potentially_slow);
    assert_eq!(fakes.rows(&mut tree), [[Some("/a")], [Some("/b")]]);
}

// QE §4.2 step 1, §8.2: the join restrictions reach the filter in order.
#[test]
fn join_restrictions_apply_to_the_filter_in_order() {
    let mut target = filter(PathRestriction::NoRestriction, "/");
    let value = PropertyValue::single(PropertyType::String, Value::String("v".into()));
    apply_join_restrictions(
        &mut target,
        vec![
            JoinRestriction::Path {
                path: "//path/from/join".to_owned(),
                restriction: PathRestriction::DirectChildren,
            },
            JoinRestriction::Path {
                path: "/content".to_owned(),
                restriction: PathRestriction::AllChildren,
            },
            JoinRestriction::Property {
                property_name: "p".to_owned(),
                operator: Operator::Equal,
                value: Some(value.clone()),
                origin: crate::query::model::values::conversion::Origin::Segment,
            },
            JoinRestriction::Property {
                property_name: "q".to_owned(),
                operator: Operator::NotEqual,
                value: None,
                origin: crate::query::model::values::conversion::Origin::Memory,
            },
        ],
        NO_STORE,
    )
    .expect("applied");
    assert_eq!(target.path, "/content");
    assert_eq!(target.path_restriction, PathRestriction::AllChildren);
    assert_eq!(target.path_plan.as_deref(), Some("//path/from/join/*"));
    let p = target.property_restriction("p").expect("p");
    assert_eq!(
        (p.first.as_ref(), p.last.as_ref()),
        (Some(&value), Some(&value))
    );
    // The filter keeps the state the join's value is, for the indexes that
    // convert it.
    assert_eq!(
        p.origin,
        crate::query::model::values::conversion::Origin::Segment
    );
    assert!(
        target
            .property_restriction("q")
            .expect("q")
            .is_not_null_restriction()
    );
}
