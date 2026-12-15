use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use crate::java_hash::{GenericJavaHashMap, GenericJavaHashSet, JavaHashed, JavaLinkedHashSet};
use crate::query::QueryError;
use crate::query::model::ast::{Constraint, DynamicOperand, JavaString, Operator, StaticOperand};

use super::STACK_DEPTH;

/// Maximum cumulative equality/set work steps permitted inside [`simplify`]
/// before refusing with [`STACK_DEPTH`] to bound crafted hash collisions.
const MAX_SIMPLIFY_WORK_STEPS: usize = 500_000;

/// Shared work budget threaded through [`simplify`] and its `JavaHashed` keys.
#[derive(Clone, Default)]
struct SimplifyBudget(Rc<Cell<usize>>);

impl SimplifyBudget {
    fn new() -> Self {
        Self(Rc::new(Cell::new(0)))
    }

    fn record(&self, steps: usize) -> bool {
        let current = self.0.get();
        if current > MAX_SIMPLIFY_WORK_STEPS {
            return true;
        }
        let next = current.saturating_add(steps);
        self.0.set(next);
        next > MAX_SIMPLIFY_WORK_STEPS
    }

    fn is_over_budget(&self) -> bool {
        self.0.get() > MAX_SIMPLIFY_WORK_STEPS
    }

    fn check(&self) -> Result<(), QueryError> {
        if self.is_over_budget() {
            return Err(QueryError::refused(
                STACK_DEPTH,
                "constraint simplification work budget exceeded",
            ));
        }
        Ok(())
    }
}

/// Keys for the OR merge map and the IN value sets. Cache the weight once
/// so a collision only walks an operand after its comparison is charged.
#[derive(Clone)]
struct BudgetedOperand<T> {
    operand: T,
    units: usize,
    budget: SimplifyBudget,
}

impl<T: JavaString> BudgetedOperand<T> {
    fn new(operand: T, budget: &SimplifyBudget) -> Result<Self, QueryError> {
        let units = operand.work_units();
        if budget.record(1 + units / 64) {
            budget.check()?;
        }
        Ok(Self {
            operand,
            units,
            budget: budget.clone(),
        })
    }
}

impl<T: JavaHashed> JavaHashed for BudgetedOperand<T> {
    fn java_hash_code(&self) -> i32 {
        self.operand.java_hash_code()
    }

    fn java_equals(&self, other: &Self) -> bool {
        let cost = 1 + self.units.saturating_add(other.units) / 64;
        self.budget.record(cost) || self.operand.java_equals(&other.operand)
    }
}

/// `ConstraintImpl.simplify()` (QL §10.2), with every override:
///
/// * `AndImpl`: the simplified children in a `LinkedHashSet`, nested
///   `AND`s unwound into it; one left is returned alone.
/// * `OrImpl`: likewise for nested `OR`s; then every `x = v` and
///   `x in(…)` leaves the set and their values gather per operand `x` in a
///   `LinkedHashMap` of `LinkedHashSet`s, re-added **after** the rest in
///   that map's order — one value as `x = v`, more as `x in(…)`.
/// * `NotImpl`: the child simplified, then its `not()` simplified when it
///   has one (`AND` → `OR` of `NOT`s and back, each simplified at once;
///   `NOT x` → `x`; `CONTAINS` ↔ `NOT CONTAINS`); `NOT` of anything else
///   stays.
/// * `InImpl`: one value → `x = v`; otherwise the values through a
///   `HashSet`, rebuilt in its order only when it dropped a duplicate.
///
/// Sets compare by Oak's `equals` ([`JavaHashed`] for [`Constraint`]). The
/// conversion keeps the tree recursion-light along the left-deep chains
/// the parser builds: a level takes over the set of the level below.
pub(crate) fn simplify(constraint: Constraint) -> Result<Constraint, QueryError> {
    let budget = SimplifyBudget::new();
    let simple = simplify_inner(constraint, false, &budget)?;
    budget.check()?;
    let polar = simple.into_polar(&budget)?;
    budget.check()?;
    let out = into_constraint(&polar, false);
    budget.check()?;
    Ok(out)
}

/// `List.hashCode()` over polar nodes in polarity `flip`.
fn list_hash_polar<'p>(items: impl IntoIterator<Item = &'p PolarNode>, flip: bool) -> i32 {
    items.into_iter().fold(1i32, |hash, item| {
        hash.wrapping_mul(31)
            .wrapping_add(item.hash_with_polarity(flip))
    })
}

fn negate_leaf_constraint(constraint: &Constraint) -> Constraint {
    match constraint {
        Constraint::Not(child) => (**child).clone(),
        Constraint::FullTextSearch { .. } => {
            let mut copy = constraint.clone();
            if let Constraint::FullTextSearch { negated, .. } = &mut copy {
                *negated = !*negated;
            }
            copy
        }
        other => Constraint::Not(Box::new(other.clone())),
    }
}

/// A simplified constraint paired with a polarity flag so De Morgan negation
/// over `OR`/`AND` flips in O(1) without re-walking or re-hashing subtrees.
#[derive(Clone)]
struct PolarNode {
    negated: bool,
    node: Rc<Node>,
}

struct Node {
    pos_hash: i32,
    budget: SimplifyBudget,
    kind: NodeKind,
}

struct LeafData {
    constraint: Constraint,
    negated: OnceCell<(i32, Constraint)>,
}

enum NodeKind {
    And {
        items: Vec<PolarNode>,
        negated: OnceCell<PolarNode>,
    },
    Or {
        items: Vec<PolarNode>,
        neg_hash: i32,
    },
    Leaf(Box<LeafData>),
}

enum Resolved<'a> {
    /// `(is_and, items, flip)`
    Group(bool, &'a [PolarNode], bool),
    Leaf(&'a Constraint),
}

impl Node {
    fn negated_leaf(leaf: &LeafData) -> &(i32, Constraint) {
        leaf.negated.get_or_init(|| {
            let c = negate_leaf_constraint(&leaf.constraint);
            (c.java_hash_code(), c)
        })
    }

    fn neg_hash(&self) -> i32 {
        match &self.kind {
            NodeKind::Or { neg_hash, .. } => *neg_hash,
            NodeKind::And { items, negated } => negated
                .get_or_init(|| negate_and_items(items, &self.budget))
                .java_hash_code(),
            NodeKind::Leaf(leaf) => Self::negated_leaf(leaf).0,
        }
    }
}

impl PolarNode {
    fn leaf(constraint: Constraint, negated: bool, budget: &SimplifyBudget) -> Self {
        let pos_hash = constraint.java_hash_code();
        let kind = NodeKind::Leaf(Box::new(LeafData {
            constraint,
            negated: OnceCell::new(),
        }));
        Self {
            negated,
            node: Rc::new(Node {
                pos_hash,
                budget: budget.clone(),
                kind,
            }),
        }
    }

    fn or(items: Vec<PolarNode>, negated: bool, budget: &SimplifyBudget) -> Self {
        let pos_hash = list_hash_polar(&items, false);
        let neg_hash = list_hash_polar(&items, true);
        let kind = NodeKind::Or { items, neg_hash };
        Self {
            negated,
            node: Rc::new(Node {
                pos_hash,
                budget: budget.clone(),
                kind,
            }),
        }
    }

    fn negate(mut self) -> Self {
        self.negated = !self.negated;
        self
    }

    fn hash_with_polarity(&self, flip: bool) -> i32 {
        if self.negated ^ flip {
            self.node.neg_hash()
        } else {
            self.node.pos_hash
        }
    }

    fn resolve(self, budget: &SimplifyBudget) -> Result<Self, QueryError> {
        if self.negated
            && let NodeKind::And { items, negated } = &self.node.kind
        {
            let resolved = negated
                .get_or_init(|| negate_and_items(items, budget))
                .clone();
            budget.check()?;
            return Ok(resolved);
        }
        Ok(self)
    }

    fn resolved_view(&self, flip: bool) -> Resolved<'_> {
        match (self.negated ^ flip, &self.node.kind) {
            (false, NodeKind::And { items, .. }) => Resolved::Group(true, items, false),
            (true, NodeKind::Or { items, .. }) => Resolved::Group(true, items, true),
            (false, NodeKind::Or { items, .. }) => Resolved::Group(false, items, false),
            (true, NodeKind::And { items, negated }) => negated
                .get_or_init(|| negate_and_items(items, &self.node.budget))
                .resolved_view(false),
            (false, NodeKind::Leaf(leaf)) => Resolved::Leaf(&leaf.constraint),
            (true, NodeKind::Leaf(leaf)) => Resolved::Leaf(&Node::negated_leaf(leaf).1),
        }
    }

    fn equals_with_polarity(&self, self_flip: bool, other: &Self, other_flip: bool) -> bool {
        if self.node.budget.is_over_budget() {
            return true;
        }
        if (self.negated ^ self_flip) == (other.negated ^ other_flip)
            && Rc::ptr_eq(&self.node, &other.node)
        {
            return true;
        }
        if self.node.budget.record(1) {
            return true;
        }
        if self.hash_with_polarity(self_flip) != other.hash_with_polarity(other_flip) {
            return self.node.budget.is_over_budget();
        }
        match (
            self.resolved_view(self_flip),
            other.resolved_view(other_flip),
        ) {
            (Resolved::Group(aa, a, af), Resolved::Group(ba, b, bf)) => {
                if aa != ba || a.len() != b.len() {
                    return self.node.budget.is_over_budget();
                }
                for (x, y) in a.iter().zip(b) {
                    if !x.equals_with_polarity(af, y, bf) {
                        return self.node.budget.is_over_budget();
                    }
                    if self.node.budget.is_over_budget() {
                        return true;
                    }
                }
                true
            }
            (Resolved::Leaf(a), Resolved::Leaf(b)) => {
                let cost = 1 + a.work_units().saturating_add(b.work_units()) / 64;
                if self.node.budget.record(cost) {
                    return true;
                }
                a.java_equals(b)
            }
            _ => self.node.budget.is_over_budget(),
        }
    }
}

impl JavaHashed for PolarNode {
    fn java_hash_code(&self) -> i32 {
        self.hash_with_polarity(false)
    }

    fn java_equals(&self, other: &Self) -> bool {
        self.equals_with_polarity(false, other, false)
    }
}

fn negate_and_items(items: &[PolarNode], budget: &SimplifyBudget) -> PolarNode {
    let mut state = OrState::default();
    for item in items {
        if absorb_into_or(&mut state, Simple::One(item.clone().negate()), budget).is_err() {
            return items.first().cloned().map_or_else(
                || PolarNode::or(Vec::new(), true, budget),
                PolarNode::negate,
            );
        }
    }
    Simple::Or(state).into_polar(budget).unwrap_or_else(|_| {
        items.first().cloned().map_or_else(
            || PolarNode::or(Vec::new(), true, budget),
            PolarNode::negate,
        )
    })
}

/// A simplified constraint, kept open so that the level above can take it
/// over: an `AND`'s set, an `OR`'s state, or any other constraint.
enum Simple {
    /// `AndImpl.simplify`'s set; one element means that element.
    And(JavaLinkedHashSet<PolarNode>),
    /// `OrImpl.simplify`'s state; one constraint means that constraint.
    Or(OrState),
    /// Every other result.
    One(PolarNode),
}

impl Simple {
    /// The polar node `simplify()` represents.
    fn into_polar(self, budget: &SimplifyBudget) -> Result<PolarNode, QueryError> {
        match self {
            Self::And(set) => {
                let mut items: Vec<PolarNode> = set.into_keys().collect();
                if items.len() == 1 {
                    return Ok(items.pop().expect("one element"));
                }
                let pos_hash = list_hash_polar(&items, false);
                let kind = NodeKind::And {
                    items,
                    negated: OnceCell::new(),
                };
                Ok(PolarNode {
                    negated: false,
                    node: Rc::new(Node {
                        pos_hash,
                        budget: budget.clone(),
                        kind,
                    }),
                })
            }
            Self::Or(state) => {
                let mut items = state.into_polar_nodes(budget)?;
                if items.len() == 1 {
                    Ok(items.pop().expect("one element"))
                } else {
                    Ok(PolarNode::or(items, false, budget))
                }
            }
            Self::One(polar) => polar.resolve(budget),
        }
    }
}

#[inline(never)]
fn into_constraint(polar: &PolarNode, flip: bool) -> Constraint {
    match polar.resolved_view(flip) {
        Resolved::Group(is_and, items, child_flip) => {
            let children = items
                .iter()
                .map(|item| into_constraint(item, child_flip))
                .collect();
            if is_and {
                Constraint::And(children)
            } else {
                Constraint::Or(children)
            }
        }
        Resolved::Leaf(constraint) => constraint.clone(),
    }
}

/// `OrImpl.simplify`'s `simplified` set after its merge: the constraints
/// that are neither `x = v` nor `x in(…)`, and the merged values per
/// operand. Adding a constraint to it and merging again gives what Oak's
/// re-merge of the re-added `x = v`/`x in(…)` gives: a merged entry's
/// values are a `LinkedHashSet`, so values seen again change nothing, and
/// no other constraint can equal a merged one (their texts differ).
#[derive(Default)]
struct OrState {
    others: JavaLinkedHashSet<PolarNode>,
    /// `in`, a `LinkedHashMap`: entries in insertion order.
    merged: Vec<(
        DynamicOperand,
        JavaLinkedHashSet<BudgetedOperand<StaticOperand>>,
    )>,
    /// The entry of each operand (`DynamicOperandImpl.equals`, by text).
    positions: GenericJavaHashMap<BudgetedOperand<DynamicOperand>, usize>,
}

impl OrState {
    fn is_empty(&self) -> bool {
        self.others.is_empty() && self.merged.is_empty()
    }

    /// `simplified.add(simple)`, then the merge.
    fn add(&mut self, item: PolarNode, budget: &SimplifyBudget) -> Result<(), QueryError> {
        let item = item.resolve(budget)?;
        if !item.negated
            && let NodeKind::Leaf(leaf) = &item.node.kind
        {
            match &leaf.constraint {
                Constraint::Comparison {
                    operand1,
                    operator: Operator::Equal,
                    operand2,
                } => return self.merge(operand1.clone(), [operand2.clone()], budget),
                Constraint::In { operand1, operand2 } => {
                    return self.merge(operand1.clone(), operand2.iter().cloned(), budget);
                }
                _ => {}
            }
        }
        if budget.record(1) {
            return budget.check();
        }
        self.others.insert(item);
        budget.check()
    }

    fn merge(
        &mut self,
        operand: DynamicOperand,
        values: impl IntoIterator<Item = StaticOperand>,
        budget: &SimplifyBudget,
    ) -> Result<(), QueryError> {
        let key = BudgetedOperand::new(operand, budget)?;
        let position = if let Some(&position) = self.positions.get(&key) {
            position
        } else {
            let position = self.merged.len();
            self.merged
                .push((key.operand.clone(), JavaLinkedHashSet::new()));
            self.positions.insert(key, position);
            position
        };
        budget.check()?;
        let set = &mut self.merged[position].1;
        for value in values {
            set.insert(BudgetedOperand::new(value, budget)?);
            budget.check()?;
        }
        Ok(())
    }

    /// A nested `OR`'s constraints, unwound into this one.
    fn absorb(&mut self, other: Self, budget: &SimplifyBudget) -> Result<(), QueryError> {
        for item in other.others.into_keys() {
            if budget.record(1) {
                return budget.check();
            }
            self.others.insert(item);
            budget.check()?;
        }
        for (operand, values) in other.merged {
            self.merge(
                operand,
                values.into_keys().map(|entry| entry.operand),
                budget,
            )?;
        }
        Ok(())
    }

    /// The constraints of the simplified `OR`, in order.
    fn into_polar_nodes(self, budget: &SimplifyBudget) -> Result<Vec<PolarNode>, QueryError> {
        budget.check()?;
        let mut items: Vec<PolarNode> = self.others.into_keys().collect();
        for (operand1, values) in self.merged {
            let mut values: Vec<StaticOperand> =
                values.into_keys().map(|entry| entry.operand).collect();
            let constraint = if values.len() == 1 {
                Constraint::Comparison {
                    operand1,
                    operator: Operator::Equal,
                    operand2: values.pop().expect("one value"),
                }
            } else {
                Constraint::In {
                    operand1,
                    operand2: values,
                }
            };
            items.push(PolarNode::leaf(constraint, false, budget));
        }
        Ok(items)
    }
}

fn absorb_into_and(
    set: &mut JavaLinkedHashSet<PolarNode>,
    child: Simple,
    budget: &SimplifyBudget,
) -> Result<(), QueryError> {
    budget.check()?;
    match child {
        // The first level below hands over its set.
        Simple::And(nested) if set.is_empty() => *set = nested,
        Simple::And(nested) => {
            for item in nested.into_keys() {
                if budget.record(1) {
                    return budget.check();
                }
                set.insert(item);
                budget.check()?;
            }
        }
        // A child that collapsed into an `AND` (an `OR` of equal `AND`s, or a
        // negated `OR`) is unwound too: Oak tests `simple instanceof AndImpl`.
        other => {
            let polar = other.into_polar(budget)?;
            if let Resolved::Group(true, items, flip) = polar.resolved_view(false) {
                for item in items {
                    if budget.record(1) {
                        return budget.check();
                    }
                    set.insert(if flip {
                        item.clone().negate()
                    } else {
                        item.clone()
                    });
                    budget.check()?;
                }
            } else {
                if budget.record(1) {
                    return budget.check();
                }
                set.insert(polar);
                budget.check()?;
            }
        }
    }
    Ok(())
}

fn absorb_into_or(
    state: &mut OrState,
    child: Simple,
    budget: &SimplifyBudget,
) -> Result<(), QueryError> {
    budget.check()?;
    match child {
        Simple::Or(nested) if state.is_empty() => *state = nested,
        Simple::Or(nested) => state.absorb(nested, budget)?,
        // A child that collapsed into an `OR` (an `AND` of equal `OR`s, or a
        // negated `AND`) is unwound too (`simple instanceof OrImpl`).
        other => {
            let polar = other.into_polar(budget)?;
            if !polar.negated
                && let NodeKind::Or { items, .. } = &polar.node.kind
            {
                for item in items {
                    state.add(item.clone(), budget)?;
                }
            } else {
                state.add(polar, budget)?;
            }
        }
    }
    Ok(())
}

/// `simplify()` of `constraint` under polarity `negated`, open for the level
/// above.
fn simplify_inner(
    constraint: Constraint,
    negated: bool,
    budget: &SimplifyBudget,
) -> Result<Simple, QueryError> {
    budget.check()?;
    match constraint {
        Constraint::And(children) if !negated => {
            let mut set = JavaLinkedHashSet::new();
            for child in children {
                let simplified = simplify_inner(child, false, budget)?;
                absorb_into_and(&mut set, simplified, budget)?;
            }
            Ok(Simple::And(set))
        }
        Constraint::And(children) => {
            let mut state = OrState::default();
            for child in children {
                let simplified = simplify_inner(child, true, budget)?;
                absorb_into_or(&mut state, simplified, budget)?;
            }
            Ok(Simple::Or(state))
        }
        Constraint::Or(children) => {
            let mut state = OrState::default();
            for child in children {
                let simplified = simplify_inner(child, false, budget)?;
                absorb_into_or(&mut state, simplified, budget)?;
            }
            if negated {
                negate_or_state(state, budget)
            } else {
                Ok(Simple::Or(state))
            }
        }
        Constraint::Not(child) => simplify_inner(*child, !negated, budget),
        Constraint::In { operand1, operand2 } => {
            let simplified = simplify_in(operand1, operand2, budget)?;
            Ok(Simple::One(PolarNode::leaf(simplified, negated, budget)))
        }
        mut fts @ Constraint::FullTextSearch { .. } => {
            if let Constraint::FullTextSearch {
                negated: fts_negated,
                ..
            } = &mut fts
            {
                *fts_negated ^= negated;
            }
            Ok(Simple::One(PolarNode::leaf(fts, false, budget)))
        }
        other => Ok(Simple::One(PolarNode::leaf(other, negated, budget))),
    }
}

fn negate_or_state(state: OrState, budget: &SimplifyBudget) -> Result<Simple, QueryError> {
    let mut items = state.into_polar_nodes(budget)?;
    if items.len() == 1 {
        Ok(Simple::One(items.pop().expect("one element").negate()))
    } else {
        Ok(Simple::One(PolarNode::or(items, true, budget)))
    }
}

/// `InImpl.simplify()`.
fn simplify_in(
    operand1: DynamicOperand,
    mut operand2: Vec<StaticOperand>,
    budget: &SimplifyBudget,
) -> Result<Constraint, QueryError> {
    if operand2.len() == 1 {
        return Ok(Constraint::Comparison {
            operand1,
            operator: Operator::Equal,
            operand2: operand2.pop().expect("one value"),
        });
    }
    // Match `GenericJavaHashSet::copy_of_collection`'s initial capacity so
    // non-budgeted iteration order stays identical to Oak.
    let initial_capacity = (operand2.len().max(12) * 4).div_ceil(3);
    let mut set = GenericJavaHashSet::with_initial_capacity(initial_capacity);
    for value in &operand2 {
        set.insert(BudgetedOperand::new(value.clone(), budget)?);
        budget.check()?;
    }
    if set.len() == 1 {
        return Ok(Constraint::Comparison {
            operand1,
            operator: Operator::Equal,
            operand2: set.into_keys().next().expect("one value").operand,
        });
    }
    if set.len() != operand2.len() {
        operand2 = set.into_keys().map(|entry| entry.operand).collect();
    }
    Ok(Constraint::In { operand1, operand2 })
}
