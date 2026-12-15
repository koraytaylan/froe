use std::time::Instant;

use super::*;
use crate::query::engine::selection::ChosenIndex;
use crate::query::indexes::property::test_support::filter;
use crate::query::model::filter::PathRestriction;
use crate::query::model::index_api::IndexPlan;

struct StubSelectors {
    names: Vec<String>,
    costs: Vec<(f64, f64)>,
    plans: Vec<Option<Rc<SelectorExecutionPlan>>>,
    conditions: Vec<Vec<JoinCondition>>,
    prepare_calls: usize,
}

impl StubSelectors {
    fn new(items: &[(&str, f64, f64)]) -> Self {
        let len = items.len();
        Self {
            names: items.iter().map(|(n, _, _)| (*n).to_owned()).collect(),
            costs: items.iter().map(|(_, b, j)| (*b, *j)).collect(),
            plans: vec![None; len],
            conditions: vec![Vec::new(); len],
            prepare_calls: 0,
        }
    }
}

impl Selectors for StubSelectors {
    fn name(&self, selector: usize) -> &str {
        &self.names[selector]
    }
    fn prepare(&mut self, selector: usize) -> Result<Rc<SelectorExecutionPlan>, QueryError> {
        self.prepare_calls += 1;
        if let Some(plan) = &self.plans[selector] {
            return Ok(Rc::clone(plan));
        }
        let (base, joined) = self.costs[selector];
        let peer_ready = self.conditions[selector].iter().any(|condition| {
            let (a, b) = condition_selectors(condition);
            let other = if a == self.names[selector] { b } else { a };
            self.names
                .iter()
                .position(|n| n == other)
                .is_some_and(|i| self.plans[i].is_some())
        });
        let plan = Rc::new(SelectorExecutionPlan {
            selector,
            index: ChosenIndex::Traversal,
            plan: IndexPlan::new("t".to_owned(), filter(PathRestriction::NoRestriction, "/")),
            cost: if peer_ready { joined } else { base },
        });
        self.plans[selector] = Some(Rc::clone(&plan));
        Ok(plan)
    }
    fn prepare_with(
        &mut self,
        selector: usize,
        plan: Rc<SelectorExecutionPlan>,
    ) -> Result<(), QueryError> {
        self.plans[selector] = Some(plan);
        Ok(())
    }
    fn unprepare(&mut self, selector: usize) {
        self.plans[selector] = None;
        self.conditions[selector].clear();
    }
    fn add_join_condition(&mut self, selector: usize, cond: &JoinCondition, _: bool) {
        self.conditions[selector].push(cond.clone());
    }
    fn set_outer_join(&mut self, _: usize, _: bool, _: bool) {}
    fn is_outer_join_right_hand_side(&self, _: usize) -> bool {
        false
    }
    fn execute(&mut self, _: usize) -> Result<(), QueryError> {
        Ok(())
    }
    fn next(&mut self, _: usize) -> Result<bool, QueryError> {
        Ok(false)
    }
    fn evaluate_join(&mut self, _: &JoinCondition) -> Result<bool, QueryError> {
        Ok(false)
    }
    fn potentially_slow(&self) -> bool {
        false
    }
}

fn build_chain_tree(count: usize) -> (JoinTree, StubSelectors) {
    build_typed_chain_tree(count, JoinType::Inner)
}

fn build_typed_chain_tree(count: usize, join_type: JoinType) -> (JoinTree, StubSelectors) {
    let names: Vec<String> = (0..count).map(|i| format!("s{i}")).collect();
    let items: Vec<(&str, f64, f64)> = names.iter().map(|n| (n.as_str(), 10.0, 1.0)).collect();
    let selectors = StubSelectors::new(&items);
    let mut tree = JoinTree {
        joins: Vec::with_capacity(count.saturating_sub(1)),
        root: Source::Selector(0),
        prepared: None,
    };
    let mut root = Source::Selector(0);
    for i in 1..count {
        let cond = JoinCondition::ChildNode {
            child: names[i].clone(),
            parent: names[i - 1].clone(),
        };
        root = tree.push(JoinNode::new(root, Source::Selector(i), join_type, cond));
    }
    tree.root = root;
    (tree, selectors)
}

fn format_shape(tree: &JoinTree, selectors: &dyn Selectors, source: Source) -> String {
    match source {
        Source::Selector(idx) => selectors.name(idx).to_owned(),
        Source::Join(idx) => format!(
            "({} inner {})",
            format_shape(tree, selectors, tree.joins[idx].left),
            format_shape(tree, selectors, tree.joins[idx].right)
        ),
    }
}

#[test]
fn four_thousand_selector_inner_join_is_refused_with_r_query_heap() {
    let (mut tree, mut selectors) = build_chain_tree(4_000);
    let started = Instant::now();
    let error = tree.prepare_query(&mut selectors).expect_err("refused");
    assert_eq!(error.refusal, Some("R-query-heap"));
    assert!(started.elapsed().as_secs_f64() < 1.0);
}

#[test]
fn inner_join_selector_cap_allows_limit_and_refuses_above() {
    let (mut ok_tree, mut ok_selectors) = build_chain_tree(MAX_INNER_JOIN_SELECTORS);
    assert!(ok_tree.prepare_query(&mut ok_selectors).is_ok());
    let (mut over_tree, mut over_selectors) = build_chain_tree(MAX_INNER_JOIN_SELECTORS + 1);
    let error = over_tree
        .prepare_query(&mut over_selectors)
        .expect_err("refused");
    assert_eq!(error.refusal, Some("R-query-heap"));
}

#[test]
fn outer_join_selector_cap_allows_limit_and_refuses_above() {
    for join_type in [JoinType::LeftOuter, JoinType::RightOuter] {
        let (mut ok_tree, mut ok_selectors) = build_typed_chain_tree(MAX_JOIN_SELECTORS, join_type);
        assert!(ok_tree.prepare_query(&mut ok_selectors).is_ok());

        let (mut over_tree, mut over_selectors) =
            build_typed_chain_tree(MAX_JOIN_SELECTORS + 1, join_type);
        let error = over_tree
            .prepare_query(&mut over_selectors)
            .expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-heap"));

        let (mut deep_tree, mut deep_selectors) = build_typed_chain_tree(4_000, join_type);
        let started = Instant::now();
        let deep_error = deep_tree
            .prepare_query(&mut deep_selectors)
            .expect_err("refused");
        assert_eq!(deep_error.refusal, Some("R-query-heap"));
        assert!(started.elapsed().as_secs_f64() < 1.0);
    }
}

#[test]
fn multi_way_join_preserves_greedy_order_and_ties() {
    let same_bc = JoinCondition::SameNode {
        selector1: "b".to_owned(),
        selector2: "c".to_owned(),
        selector2_path: ".".to_owned(),
    };
    let child = |c: &str, p: &str| JoinCondition::ChildNode {
        child: c.to_owned(),
        parent: p.to_owned(),
    };
    let mut tree = JoinTree {
        joins: Vec::new(),
        root: Source::Selector(0),
        prepared: None,
    };
    let j_ab = tree.push(JoinNode::new(
        Source::Selector(0),
        Source::Selector(1),
        JoinType::Inner,
        child("b", "a"),
    ));
    let j_cd = tree.push(JoinNode::new(
        Source::Selector(2),
        Source::Selector(3),
        JoinType::Inner,
        child("d", "c"),
    ));
    tree.root = tree.push(JoinNode::new(j_ab, j_cd, JoinType::Inner, same_bc.clone()));
    let mut selectors = StubSelectors::new(&[
        ("a", 10.0, 10.0),
        ("b", 10.0, 2.0),
        ("c", 5.0, 5.0),
        ("d", 10.0, 2.0),
    ]);
    let prepared = tree.prepare_query(&mut selectors).expect("prepared");
    assert_eq!(prepared.cost.to_bits(), 33.0_f64.to_bits());
    assert_eq!(
        format_shape(&tree, &selectors, tree.root),
        "(((c inner b) inner d) inner a)"
    );
    let Source::Join(r) = tree.root else {
        panic!("join");
    };
    let Source::Join(cd) = tree.joins[r].left else {
        panic!("join");
    };
    let Source::Join(cb) = tree.joins[cd].left else {
        panic!("join");
    };
    assert_eq!(tree.joins[cb].condition, same_bc);
}

#[test]
fn sixty_four_selector_star_join_refuses_within_max_join_prepare_steps() {
    let names: Vec<String> = (0..MAX_JOIN_SELECTORS).map(|i| format!("s{i}")).collect();
    let items: Vec<(&str, f64, f64)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), if i == 0 { 1.0 } else { 10.0 }, 1.0))
        .collect();
    let mut selectors = StubSelectors::new(&items);
    let mut tree = JoinTree {
        joins: Vec::with_capacity(MAX_JOIN_SELECTORS - 1),
        root: Source::Selector(0),
        prepared: None,
    };
    let mut root = Source::Selector(0);
    for i in 1..MAX_JOIN_SELECTORS {
        let cond = JoinCondition::ChildNode {
            child: names[i].clone(),
            parent: names[0].clone(),
        };
        root = tree.push(JoinNode::new(
            root,
            Source::Selector(i),
            JoinType::Inner,
            cond,
        ));
    }
    tree.root = root;

    let started = Instant::now();
    let error = tree
        .prepare_query(&mut selectors)
        .expect_err("64-selector star join must refuse");
    assert_eq!(error.refusal, Some("R-query-heap"));
    assert_eq!(selectors.prepare_calls, MAX_JOIN_PREPARE_STEPS);
    assert!(started.elapsed().as_secs_f64() < 1.0);
}
