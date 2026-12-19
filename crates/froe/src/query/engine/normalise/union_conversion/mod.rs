//! `QueryImpl.buildAlternativeQuery` (QE §2.2, QL §10.4): the constraint's
//! `convertToUnion()`, and a union of copies of the query, one per member,
//! each with its statement recomposed.
//!
//! **Conversion** (`oak-core` `query/ast/`, 1.90.0):
//!
//! * `ConstraintImpl.convertToUnion()`: empty (no union).
//! * `OrImpl`: a `HashSet` of each child's conversion, or of the child
//!   itself where that is empty. Its order is Java's ([`GenericJavaHashSet`]
//!   over Oak's `hashCode`), rebuilt level by level as Oak rebuilds it: a
//!   left-deep chain copies the set below into a new one at every level,
//!   and a copy may order a crowded slot differently from the original.
//! * `AndImpl`: the children's conversions gather in a `LinkedHashSet`
//!   `union` (past `MAX_UNION` elements, `TOO_MANY_UNION`), the
//!   unconverted children in a `HashSet` `nonUnion`. With `union` not empty
//!   and exactly one `nonUnion` element `r`, the result is `c AND r` for
//!   each `c` of `union`; otherwise (`SQL2_OPTIMIZATION_2`)
//!   `addToUnionList`: `pullOrRight()` moves the first `OR` of the
//!   flattened `AND` last, and each child of the last `OR` in list order
//!   recurses on `AND(first…, child)`; an `AND` with no `OR` to pull adds
//!   itself. A result of one element is no union.
//!
//! `TOO_MANY_UNION` (an `UnsupportedOperationException`) makes
//! `buildAlternativeQuery` return the query itself.
//!
//! **Bounds.** Oak recurses over the alternative once per member (`init`,
//! `prepare`, `toString`); the image answered a 4000-member alternative
//! (the 3999-operator `OR` chain of QL §13.5), so froe builds at most
//! [`MEMBER_LIMIT`] members and refuses a larger one by
//! `R-query-stack-depth`. A set past that limit is not kept in full: what
//! follows from it is decided by its size alone (an `AND` above it throws
//! `TOO_MANY_UNION`, anything else keeps it past the limit). Equal children
//! of one `OR` give `addToUnionList` equal results, so the second is
//! skipped: Oak repeats the work (exponentially, for `(x OR x) AND (y OR
//! y) …`) to the same set.
//!
//! **Identity.** `AndImpl`, `OrImpl` and `InImpl` equal only their own
//! class, every other constraint any constraint of its text; no
//! `AND`/`OR`/`IN` text equals another class's (theirs start with `(` or
//! hold ` in(`), so the equality here is symmetric where Java's is not.

mod budget;
mod recompose;

#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::java_hash::{GenericJavaHashSet, JavaHashed, JavaLinkedHashSet};
use crate::query::QueryError;
use crate::query::model::ast::{
    Constraint, DynamicOperand, JavaString, Query, Statement, StaticOperand,
};
use crate::query::model::settings::Settings;

use recompose::{build, copied_constraint};

use super::{STACK_DEPTH, on_sized_thread};

/// The most members froe builds an alternative of: the image answered
/// the 4000-member alternative of a 3999-operator `OR` chain (QL §13.5);
/// larger ones were not measured.
pub(super) const MEMBER_LIMIT: usize = 4000;

/// Maximum cumulative recursive expansion steps in `add_to_union_list`.
/// Bounds exponential branch expansion even when distinct `OR` branches
/// collapse to equal flattened `AND` keys in `Target::set`.
const MAX_UNION_EXPANSION_STEPS: usize = MEMBER_LIMIT * 4;

/// Maximum cumulative conversion work steps (`convert_or` insertions and
/// `Key::java_equals` comparisons) to bound worst-case hash-collision scans.
const MAX_UNION_WORK_STEPS: usize = 500_000;

/// `QueryImpl.buildAlternativeQuery()` of the parsed, un-initialised
/// `query` (QE §2.2): `None` where Oak returns the query itself — no
/// constraint, a conversion of at most one member, or `TOO_MANY_UNION`.
///
/// The union is `union(qn, union(qn-1, … union(q2, q1)))` over the
/// members `c1…cn` in the conversion's order, each `qi` a `copyOf()` of
/// the query (columns, source, `distinct`, `explain`, `measure`,
/// `internal` and options; no limit or offset) with `ci` as its
/// constraint and its statement recomposed. Every union and query gets the
/// query's orderings (`UnionQueryImpl.setOrderings`), each union the
/// query's `explain`, `measure` and `internal`; unions are not `ALL`.
///
/// The caller decides whether to ask (`isSql2Optimisation`, not for an
/// internal query, QL §1.2 step 4); `settings` gives `MAX_UNION` and
/// `SQL2_OPTIMIZATION_2`.
///
/// # Errors
///
/// A `StringIndexOutOfBoundsException` where `recomposeStatement` cuts
/// past the statement's end (its upper-case form is longer), and
/// `R-query-stack-depth` for an alternative of more than [`MEMBER_LIMIT`]
/// members or exhausted conversion work or expansion budgets.
/// `R-query-heap` if the copies exceed the aggregate size budget.
pub(crate) fn alternative(
    query: &Query,
    settings: &Settings,
) -> Result<Option<Statement>, QueryError> {
    let Some(constraint) = &query.constraint else {
        return Ok(None);
    };
    on_sized_thread(move || {
        let mut conversion = Conversion::new(settings);
        let members = match conversion.convert(constraint) {
            Err(TooManyUnion) | Ok(Members::NoOr | Members::Empty) => return Ok(None),
            Ok(Members::Oversized(limit)) => return Err(limit.refusal()),
            Ok(Members::Set(set)) => set.into_keys().collect::<Vec<_>>(),
            Ok(Members::List(list)) => list,
        };
        if members.len() <= 1 {
            return Ok(None);
        }
        build(query, members).map(Some)
    })
}

/// `QueryImpl.TOO_MANY_UNION`, thrown by `AndImpl.convertToUnion`.
#[derive(Debug)]
struct TooManyUnion;

/// Preserve why conversion stopped, including through enclosing ORs.
enum ConversionLimit {
    Members,
    Work,
    Expansion,
}

impl ConversionLimit {
    fn refusal(self) -> QueryError {
        let message = match self {
            Self::Members => format!(
                "the OR to UNION alternative has more than {MEMBER_LIMIT} queries, \
                 past the depth the image was measured to answer"
            ),
            Self::Work => format!(
                "OR to UNION conversion work budget exceeded ({MAX_UNION_WORK_STEPS} steps)"
            ),
            Self::Expansion => {
                format!("OR to UNION expansion budget exceeded ({MAX_UNION_EXPANSION_STEPS} steps)")
            }
        };
        QueryError::refused(STACK_DEPTH, message)
    }
}

/// A conversion's set.
enum Members<'a> {
    /// No union and no OR reachable by flattening ANDs.
    NoOr,
    /// No union, but a parent AND can still pull an OR from this subtree.
    Empty,
    /// A `HashSet` from `OrImpl`, kept directly so a parent `OrImpl` can
    /// reuse it without quadratic copying.
    Set(GenericJavaHashSet<Key<'a>>),
    /// An ordered list from `AndImpl`.
    List(Vec<Key<'a>>),
    /// Conversion stopped at a resource limit.
    Oversized(ConversionLimit),
}

fn record_work_in(work_steps: &Cell<usize>, steps: usize) -> bool {
    let current = work_steps.get();
    if current > MAX_UNION_WORK_STEPS {
        return true;
    }
    let next = current.saturating_add(steps);
    work_steps.set(next);
    next > MAX_UNION_WORK_STEPS
}

/// Borrowed wrapper for `StaticOperand` inside `GenericJavaHashSet` so
/// `Constraint::In` set construction and equality checks never clone operands
/// and charge proportional work into `work_steps`.
#[derive(Clone)]
struct BudgetedOperandRef<'a> {
    operand: &'a StaticOperand,
    work_steps: Rc<Cell<usize>>,
}

impl JavaHashed for BudgetedOperandRef<'_> {
    fn java_hash_code(&self) -> i32 {
        self.operand.java_hash_code()
    }

    fn java_equals(&self, other: &Self) -> bool {
        #[cfg(test)]
        crate::query::model::ast::work::tick();
        if self.work_steps.get() > MAX_UNION_WORK_STEPS {
            return true;
        }
        let cost = 1 + self
            .operand
            .work_units()
            .saturating_add(other.operand.work_units())
            / 64;
        if record_work_in(&self.work_steps, cost) {
            return true;
        }
        self.operand.java_equals(other.operand)
    }

    fn java_compare_to(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.operand.java_compare_to(other.operand)
    }
}

/// Cached operand weight and O(1) signature for a `Constraint::In`'s value set.
struct InSetSignature<'a> {
    operand: &'a DynamicOperand,
    operand_units: usize,
    unique_len: usize,
    hash_sum: u64,
    hash_xor: u64,
    set: GenericJavaHashSet<BudgetedOperandRef<'a>>,
}

impl<'a> InSetSignature<'a> {
    fn empty(operand: &'a DynamicOperand, operand_units: usize) -> Self {
        Self {
            operand,
            operand_units,
            unique_len: 0,
            hash_sum: 0,
            hash_xor: 0,
            set: GenericJavaHashSet::new(),
        }
    }

    fn new(
        operand: &'a DynamicOperand,
        values: &'a [StaticOperand],
        shared: &ConversionShared<'a>,
    ) -> Self {
        let operand_units = operand.work_units();
        if shared.record_work(1 + operand_units / 64) || values.is_empty() {
            return Self::empty(operand, operand_units);
        }
        // Match `GenericJavaHashSet::copy_of_collection`'s initial capacity
        // so non-budgeted iteration order stays identical to Oak.
        let initial_capacity = (values.len().max(12) * 4).div_ceil(3);
        let mut set = GenericJavaHashSet::with_initial_capacity(initial_capacity);
        for value in values {
            let cost = 1 + value.work_units() / 64;
            if shared.record_work(cost) {
                return Self::empty(operand, operand_units);
            }
            set.insert(BudgetedOperandRef {
                operand: value,
                work_steps: Rc::clone(&shared.work_steps),
            });
            if shared.is_over_budget() {
                return Self::empty(operand, operand_units);
            }
        }
        let mut hash_sum = 0_u64;
        let mut hash_xor = 0_u64;
        for elem in set.iter() {
            let mixed = elem.operand.strong_hash();
            hash_sum = hash_sum.wrapping_add(mixed);
            hash_xor ^= mixed;
        }
        Self {
            operand,
            operand_units,
            unique_len: set.len(),
            hash_sum,
            hash_xor,
            set,
        }
    }

    fn matches(&self, other: &Self, shared: &ConversionShared<'a>) -> bool {
        let cost = 1 + self.operand_units.saturating_add(other.operand_units) / 64;
        self.matches_header(other)
            && !shared.record_work(cost)
            && self.operand.java_equals(other.operand)
            && self.matches_elements(other, shared)
    }

    fn matches_header(&self, other: &Self) -> bool {
        self.unique_len == other.unique_len
            && self.hash_sum == other.hash_sum
            && self.hash_xor == other.hash_xor
    }

    fn matches_elements(&self, other: &Self, shared: &ConversionShared<'a>) -> bool {
        if shared.is_over_budget() {
            return false;
        }
        if self.unique_len == 0 {
            return true;
        }
        for value in other.set.iter() {
            if shared.record_work(1) {
                return false;
            }
            let found = self.set.contains(value);
            if shared.is_over_budget() || !found {
                return false;
            }
        }
        true
    }
}

/// Shared conversion context for cached `Constraint::In` signatures and
/// cumulative work accounting.
struct ConversionShared<'a> {
    in_sigs: RefCell<HashMap<*const Constraint, Rc<InSetSignature<'a>>>>,
    work_steps: Rc<Cell<usize>>,
}

impl<'a> ConversionShared<'a> {
    fn new() -> Self {
        Self {
            in_sigs: RefCell::new(HashMap::new()),
            work_steps: Rc::new(Cell::new(0)),
        }
    }

    fn in_signature(
        &self,
        constraint: &'a Constraint,
        operand: &'a DynamicOperand,
        values: &'a [StaticOperand],
    ) -> Rc<InSetSignature<'a>> {
        if self.is_over_budget() {
            return Rc::new(InSetSignature::empty(operand, 0));
        }
        let address: *const Constraint = constraint;
        if let Some(existing) = self.in_sigs.borrow().get(&address).cloned() {
            return existing;
        }
        let built = Rc::new(InSetSignature::new(operand, values, self));
        if !self.is_over_budget() {
            self.in_sigs.borrow_mut().insert(address, Rc::clone(&built));
        }
        built
    }

    fn record_work(&self, steps: usize) -> bool {
        record_work_in(&self.work_steps, steps)
    }

    fn is_over_budget(&self) -> bool {
        self.work_steps.get() > MAX_UNION_WORK_STEPS
    }
}

/// A constraint of the conversion: one of the parsed tree, or an `AND`
/// the conversion builds (Oak shares the children by reference).
#[derive(Clone)]
enum Node<'a> {
    Tree(&'a Constraint),
    And(Rc<NewAnd<'a>>),
}

/// A built `AndImpl` and its `hashCode()`.
struct NewAnd<'a> {
    items: Vec<Node<'a>>,
    hash: i32,
}

impl<'a> Node<'a> {
    /// The children of an `AND`, or `None`.
    fn and_items(&self) -> Option<Vec<Node<'a>>> {
        match self {
            Self::Tree(Constraint::And(children)) => {
                Some(children.iter().map(Node::Tree).collect())
            }
            Self::And(and) => Some(and.items.clone()),
            Self::Tree(_) => None,
        }
    }

    /// The children of a parsed `OR`, or `None`.
    fn or_children(&self) -> Option<&'a [Constraint]> {
        match self {
            Self::Tree(Constraint::Or(children)) => Some(children),
            _ => None,
        }
    }

    /// The constraint the node stands for (`copyElementAndCheckReference`).
    fn to_constraint(&self) -> Constraint {
        match self {
            Self::Tree(constraint) => copied_constraint(constraint),
            Self::And(and) => Constraint::And(and.items.iter().map(Node::to_constraint).collect()),
        }
    }

    /// Oak's `equals`, with `self` the receiver.
    fn equals(&self, other: &Self, shared: &ConversionShared<'a>) -> bool {
        if shared.is_over_budget() {
            return true;
        }
        match (self.and_items(), other.and_items()) {
            (Some(mine), Some(theirs)) => {
                if mine.len() != theirs.len() {
                    let _ = shared.record_work(1);
                    return shared.is_over_budget();
                }
                for (a, b) in mine.iter().zip(&theirs) {
                    if !a.equals(b, shared) {
                        return shared.is_over_budget();
                    }
                    if shared.is_over_budget() {
                        return true;
                    }
                }
                true
            }
            (Some(_), None) | (None, Some(_)) => {
                let _ = shared.record_work(1);
                shared.is_over_budget()
            }
            (None, None) => match (self, other) {
                (
                    Self::Tree(
                        my_tree @ Constraint::In {
                            operand1: my_op1,
                            operand2: my_op2,
                        },
                    ),
                    Self::Tree(
                        their_tree @ Constraint::In {
                            operand1: their_op1,
                            operand2: their_op2,
                        },
                    ),
                ) => {
                    let my_sig = shared.in_signature(my_tree, my_op1, my_op2);
                    let their_sig = shared.in_signature(their_tree, their_op1, their_op2);
                    my_sig.matches(&their_sig, shared) || shared.is_over_budget()
                }
                (Self::Tree(mine), Self::Tree(theirs)) => {
                    let cost = 1 + mine.work_units().saturating_add(theirs.work_units()) / 64;
                    if shared.record_work(cost) {
                        return true;
                    }
                    mine.java_equals(theirs)
                }
                _ => false,
            },
        }
    }
}

/// A set element: a node, its hash, optional cached `Constraint::In`
/// signature, and shared conversion work context.
#[derive(Clone)]
struct Key<'a> {
    node: Node<'a>,
    hash: i32,
    in_sig: Option<Rc<InSetSignature<'a>>>,
    shared: Rc<ConversionShared<'a>>,
}

impl JavaHashed for Key<'_> {
    fn java_hash_code(&self) -> i32 {
        self.hash
    }

    fn java_equals(&self, other: &Self) -> bool {
        #[cfg(test)]
        crate::query::model::ast::work::tick();
        if self.shared.record_work(1) {
            return true;
        }
        if let (Some(mine), Some(theirs)) = (&self.in_sig, &other.in_sig) {
            return mine.matches(theirs, &self.shared) || self.shared.is_over_budget();
        }
        self.node.equals(&other.node, &self.shared)
    }
}

/// `addToUnionList`'s target.
struct Target<'a> {
    set: JavaLinkedHashSet<Key<'a>>,
    oversized: bool,
    steps: usize,
}

/// One `convertToUnion()` of a parsed constraint.
struct Conversion<'s, 'a> {
    settings: &'s Settings,
    /// The parsed constraints' hashes, by address.
    hashes: HashMap<*const Constraint, i32>,
    #[cfg(test)]
    flattened_nodes: usize,
    /// Shared `Constraint::In` signatures and cumulative work counter.
    shared: Rc<ConversionShared<'a>>,
}

impl<'s, 'a> Conversion<'s, 'a> {
    fn new(settings: &'s Settings) -> Self {
        Self {
            settings,
            hashes: HashMap::new(),
            #[cfg(test)]
            flattened_nodes: 0,
            shared: Rc::new(ConversionShared::new()),
        }
    }

    /// `hashCode()` of a parsed constraint.
    fn tree_hash(&mut self, constraint: &Constraint) -> i32 {
        let address: *const Constraint = constraint;
        if let Some(&hash) = self.hashes.get(&address) {
            return hash;
        }
        let hash = match constraint {
            Constraint::And(children) | Constraint::Or(children) => {
                children.iter().fold(1i32, |hash, child| {
                    hash.wrapping_mul(31).wrapping_add(self.tree_hash(child))
                })
            }
            other => other.java_hash_code(),
        };
        self.hashes.insert(address, hash);
        hash
    }

    fn key(&mut self, node: Node<'a>) -> Key<'a> {
        let hash = match &node {
            Node::Tree(constraint) => self.tree_hash(constraint),
            Node::And(and) => and.hash,
        };
        let in_sig = match node {
            Node::Tree(constraint @ Constraint::In { operand1, operand2 }) => {
                Some(self.shared.in_signature(constraint, operand1, operand2))
            }
            _ => None,
        };
        Key {
            node,
            hash,
            in_sig,
            shared: Rc::clone(&self.shared),
        }
    }

    /// `new AndImpl(items)`.
    fn new_and(&mut self, items: Vec<Node<'a>>) -> Node<'a> {
        let mut hash = 1i32;
        for item in &items {
            let item_hash = match item {
                Node::Tree(constraint) => self.tree_hash(constraint),
                Node::And(and) => and.hash,
            };
            hash = hash.wrapping_mul(31).wrapping_add(item_hash);
        }
        Node::And(Rc::new(NewAnd { items, hash }))
    }

    /// `convertToUnion()` of a parsed constraint.
    fn convert(&mut self, constraint: &'a Constraint) -> Result<Members<'a>, TooManyUnion> {
        match constraint {
            Constraint::Or(children) => self.convert_or(children),
            Constraint::And(children) => self.convert_and(constraint, children),
            _ => Ok(Members::NoOr),
        }
    }

    /// `OrImpl.convertToUnion()`.
    fn convert_or(&mut self, children: &'a [Constraint]) -> Result<Members<'a>, TooManyUnion> {
        if self.shared.is_over_budget() {
            return Ok(Members::Oversized(ConversionLimit::Work));
        }
        let mut result: Option<GenericJavaHashSet<Key<'a>>> = None;
        let mut limit = None;
        for child in children {
            if self.shared.is_over_budget() {
                return Ok(Members::Oversized(ConversionLimit::Work));
            }
            let converted = self.convert(child)?;
            if self.shared.is_over_budget() {
                return Ok(Members::Oversized(ConversionLimit::Work));
            }
            if limit.is_some() {
                continue;
            }
            limit = self.merge_or_child(child, converted, &mut result);
            if self.shared.is_over_budget() {
                return Ok(Members::Oversized(ConversionLimit::Work));
            }
            if limit.is_some() {
                result = None;
            }
        }
        Ok(if let Some(reason) = limit {
            Members::Oversized(reason)
        } else {
            match result {
                Some(set) if !set.is_empty() => Members::Set(set),
                _ => Members::Empty,
            }
        })
    }

    fn merge_or_child(
        &mut self,
        child: &'a Constraint,
        converted: Members<'a>,
        result: &mut Option<GenericJavaHashSet<Key<'a>>>,
    ) -> Option<ConversionLimit> {
        let too_many = match converted {
            Members::NoOr | Members::Empty => self.insert_or_child(child, result),
            Members::Set(set) if set.is_empty() => self.insert_or_child(child, result),
            Members::Set(set) => {
                if let Some(target) = result {
                    self.insert_or_many(set.into_keys(), target)
                } else {
                    let too_many = set.len() > MEMBER_LIMIT;
                    *result = Some(set);
                    too_many
                }
            }
            Members::List(members) if members.is_empty() => self.insert_or_child(child, result),
            Members::List(members) => {
                let target = result.get_or_insert_with(GenericJavaHashSet::new);
                self.insert_or_many(members, target)
            }
            Members::Oversized(reason) => return Some(reason),
        };
        too_many.then_some(ConversionLimit::Members)
    }

    fn insert_or_child(
        &mut self,
        child: &'a Constraint,
        result: &mut Option<GenericJavaHashSet<Key<'a>>>,
    ) -> bool {
        if self.shared.record_work(1) {
            return true;
        }
        let key = self.key(Node::Tree(child));
        if self.shared.is_over_budget() {
            return true;
        }
        let target = result.get_or_insert_with(GenericJavaHashSet::new);
        target.insert(key);
        self.shared.is_over_budget() || target.len() > MEMBER_LIMIT
    }

    fn insert_or_many(
        &self,
        keys: impl IntoIterator<Item = Key<'a>>,
        target: &mut GenericJavaHashSet<Key<'a>>,
    ) -> bool {
        for member in keys {
            if self.shared.record_work(1) {
                return true;
            }
            target.insert(member);
            if self.shared.is_over_budget() || target.len() > MEMBER_LIMIT {
                return true;
            }
        }
        false
    }

    fn push_non_union(&mut self, child: &'a Constraint, non_union: &mut Vec<Key<'a>>) {
        let key = self.key(Node::Tree(child));
        if self.shared.is_over_budget() {
            return;
        }
        if non_union.len() < 2
            && !non_union
                .iter()
                .any(|old| old.hash == key.hash && key.java_equals(old))
        {
            non_union.push(key);
        }
    }

    /// `AndImpl.convertToUnion()`.
    fn convert_and(
        &mut self,
        this: &'a Constraint,
        children: &'a [Constraint],
    ) -> Result<Members<'a>, TooManyUnion> {
        if self.shared.is_over_budget() {
            return Ok(Members::Oversized(ConversionLimit::Work));
        }
        let mut has_or = false;
        let mut union = JavaLinkedHashSet::new();
        // `nonUnion`: only whether it holds exactly one element matters.
        let mut non_union: Vec<Key<'a>> = Vec::new();
        for child in children {
            if self.shared.is_over_budget() {
                return Ok(Members::Oversized(ConversionLimit::Work));
            }
            let converted = self.convert(child)?;
            if self.shared.is_over_budget() {
                return Ok(Members::Oversized(ConversionLimit::Work));
            }
            has_or |= !matches!(converted, Members::NoOr);
            match converted {
                Members::NoOr | Members::Empty => self.push_non_union(child, &mut non_union),
                Members::Set(set) if set.is_empty() => {
                    self.push_non_union(child, &mut non_union);
                }
                Members::List(members) if members.is_empty() => {
                    self.push_non_union(child, &mut non_union);
                }
                Members::Set(set) => self.extend_and_union(set.into_keys(), &mut union)?,
                Members::List(members) => self.extend_and_union(members, &mut union)?,
                // More than `MAX_UNION` at once.
                Members::Oversized(_) => return Err(TooManyUnion),
            }
            if self.shared.is_over_budget() {
                return Ok(Members::Oversized(ConversionLimit::Work));
            }
        }
        // With no OR to pull, addToUnionList would only add this AND.
        // Propagate that fact instead of flattening every prefix again.
        if !has_or {
            return Ok(Members::NoOr);
        }
        if !union.is_empty() && non_union.len() == 1 {
            let right = non_union.pop().expect("one element").node;
            let result = union
                .into_keys()
                .map(|member| {
                    let and = self.new_and(vec![member.node, right.clone()]);
                    self.key(and)
                })
                .collect();
            return Ok(if self.shared.is_over_budget() {
                Members::Oversized(ConversionLimit::Work)
            } else {
                Members::List(result)
            });
        }
        if !self.settings.sql2_optimisation_2 {
            return Ok(Members::Empty);
        }
        let mut target = Target {
            set: JavaLinkedHashSet::new(),
            oversized: false,
            steps: 0,
        };
        self.add_to_union_list(Node::Tree(this), &mut target);
        if self.shared.is_over_budget() {
            return Ok(Members::Oversized(ConversionLimit::Work));
        }
        if target.steps > MAX_UNION_EXPANSION_STEPS {
            return Ok(Members::Oversized(ConversionLimit::Expansion));
        }
        if target.oversized {
            return Ok(Members::Oversized(ConversionLimit::Members));
        }
        Ok(if target.set.len() == 1 {
            Members::Empty
        } else {
            Members::List(target.set.into_keys().collect())
        })
    }

    fn extend_and_union(
        &self,
        members: impl IntoIterator<Item = Key<'a>>,
        union: &mut JavaLinkedHashSet<Key<'a>>,
    ) -> Result<(), TooManyUnion> {
        for member in members {
            if self.shared.record_work(1) {
                return Ok(());
            }
            union.insert(member);
            if self.shared.is_over_budget() {
                return Ok(());
            }
            if union.len() > self.settings.max_union {
                return Err(TooManyUnion);
            }
        }
        Ok(())
    }

    /// `AndImpl.addToUnionList(target)` of the `AND` `this`.
    fn add_to_union_list(&mut self, this: Node<'a>, target: &mut Target<'a>) {
        if target.oversized || self.shared.is_over_budget() {
            target.oversized = true;
            target.set = JavaLinkedHashSet::new();
            return;
        }
        let and = self.pull_or_right(&this);
        let items = and.and_items().expect("an AND");
        // Each recursive branch retains a copy of the flattened AND.
        // Charge one step per 64 references, bounding even wide branches
        // to roughly a million references per expansion.
        target.steps = target.steps.saturating_add(items.len().div_ceil(64));
        if target.steps > MAX_UNION_EXPANSION_STEPS {
            target.oversized = true;
            target.set = JavaLinkedHashSet::new();
            return;
        }
        let (last, first) = items.split_last().expect("an AND has children");
        if let Some(children) = last.or_children() {
            let mut seen = JavaLinkedHashSet::new();
            for child in children {
                // An equal child adds what the first one added.
                let key = self.key(Node::Tree(child));
                if self.shared.is_over_budget() {
                    target.oversized = true;
                    target.set = JavaLinkedHashSet::new();
                    return;
                }
                let inserted = seen.insert(key);
                if self.shared.is_over_budget() {
                    target.oversized = true;
                    target.set = JavaLinkedHashSet::new();
                    return;
                }
                if !inserted {
                    continue;
                }
                let mut members = first.to_vec();
                members.push(Node::Tree(child));
                let and = self.new_and(members);
                self.add_to_union_list(and, target);
                if target.oversized || self.shared.is_over_budget() {
                    target.oversized = true;
                    target.set = JavaLinkedHashSet::new();
                    return;
                }
            }
            return;
        }
        let key = self.key(this);
        if self.shared.is_over_budget() {
            target.oversized = true;
            target.set = JavaLinkedHashSet::new();
            return;
        }
        target.set.insert(key);
        if target.set.len() > MEMBER_LIMIT || self.shared.is_over_budget() {
            target.oversized = true;
            target.set = JavaLinkedHashSet::new();
        }
    }

    /// `AndImpl.pullOrRight()`: `this` when its last child is an `OR` or
    /// no other `OR` is found; otherwise a new `AND` of the flattened
    /// children (`getAllAndConditions`) with the first `OR` among all but
    /// the last moved last.
    fn pull_or_right(&mut self, this: &Node<'a>) -> Node<'a> {
        let items = this.and_items().expect("an AND");
        if items.last().and_then(Node::or_children).is_some() {
            return this.clone();
        }
        let mut all = Vec::new();
        let mut pending: Vec<Node<'a>> = items.into_iter().rev().collect();
        while let Some(node) = pending.pop() {
            #[cfg(test)]
            {
                self.flattened_nodes += 1;
            }
            match node.and_items() {
                Some(nested) => pending.extend(nested.into_iter().rev()),
                None => all.push(node),
            }
        }
        let Some(position) = all[..all.len().saturating_sub(1)]
            .iter()
            .position(|node| node.or_children().is_some())
        else {
            return this.clone();
        };
        let or = all.remove(position);
        all.push(or);
        self.new_and(all)
    }
}
