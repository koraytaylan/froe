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

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::java::unicode::character;
use crate::java_hash::{GenericJavaHashSet, JavaHashed, JavaLinkedHashSet};
use crate::query::QueryError;
use crate::query::model::ast::{
    Constraint, DynamicOperand, JavaString, Ordering, Query, Statement, StaticOperand, Union,
};
use crate::query::model::settings::Settings;
use crate::query::model::values::JavaText;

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

/// `java.lang.StringIndexOutOfBoundsException`.
const STRING_INDEX_OUT_OF_BOUNDS: &str = "java.lang.StringIndexOutOfBoundsException";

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

/// The union of `query`'s copies, one per member constraint.
fn build(query: &Query, members: Vec<Key<'_>>) -> Result<Statement, QueryError> {
    let recomposer = Recomposer::new(&query.statement);
    let prefix = usize::try_from(recomposer.where_end).unwrap_or(0);
    let suffix = recomposer
        .order_by
        .map_or(0, |start| recomposer.original.len().saturating_sub(start));
    budget::check(query, &members, prefix.saturating_add(suffix))?;
    let copy = |constraint: Constraint| -> Result<Query, QueryError> {
        let mut copy = Query {
            columns: query.columns.clone(),
            source: query.source.clone(),
            constraint: Some(constraint),
            // Set by the union (`setOrderings`), after the statement.
            orderings: Vec::new(),
            distinct: query.distinct,
            explain: query.explain,
            measure: query.measure,
            internal: query.internal,
            options: query.options.clone(),
            statement: JavaText::new(),
            limit: None,
            offset: None,
        };
        copy.statement = recomposer.recompose(&copy)?;
        copy.orderings = query.orderings.iter().map(copied_ordering).collect();
        Ok(copy)
    };
    let union = |left: Query, right: Statement| {
        Statement::Union(Box::new(Union {
            left: Statement::Query(left),
            right,
            all: false,
            orderings: query.orderings.clone(),
            explain: query.explain,
            measure: query.measure,
            internal: query.internal,
            limit: None,
            offset: None,
        }))
    };
    let mut left: Option<Query> = None;
    let mut right: Option<Statement> = None;
    for member in members {
        if let Some(previous) = left.take() {
            right = Some(match right.take() {
                Some(right) => union(previous, right),
                None => Statement::Query(previous),
            });
        }
        left = Some(copy(member.node.to_constraint())?);
    }
    match (left, right) {
        (Some(left), Some(right)) => Ok(union(left, right)),
        _ => unreachable!("an alternative has two members or more"),
    }
}

/// `copyElementAndCheckReference(c)`: `c.copyOf()`, whose comparisons
/// and `IN`s copy their dynamic operand with `createCopy()`.
fn copied_constraint(constraint: &Constraint) -> Constraint {
    match constraint {
        Constraint::And(children) => {
            Constraint::And(children.iter().map(copied_constraint).collect())
        }
        Constraint::Or(children) => {
            Constraint::Or(children.iter().map(copied_constraint).collect())
        }
        Constraint::Not(child) => Constraint::Not(Box::new(copied_constraint(child))),
        Constraint::Comparison {
            operand1,
            operator,
            operand2,
        } => Constraint::Comparison {
            operand1: copied_operand(operand1),
            operator: *operator,
            operand2: operand2.clone(),
        },
        Constraint::In { operand1, operand2 } => Constraint::In {
            operand1: copied_operand(operand1),
            operand2: operand2.clone(),
        },
        other => other.clone(),
    }
}

/// `OrderingImpl.createCopy()`, as `UnionQueryImpl.setOrderings` copies
/// each ordering for each side.
fn copied_ordering(ordering: &Ordering) -> Ordering {
    Ordering {
        operand: copied_operand(&ordering.operand),
        descending: ordering.descending,
    }
}

/// `DynamicOperandImpl.createCopy()`: `PropertyValueImpl`'s keeps the
/// selector and the name but not the type of `PROPERTY(p, 'type')`
/// (`new PropertyValueImpl(selectorName, propertyName)`); the functions
/// copy their operands; the rest copy whole.
fn copied_operand(operand: &DynamicOperand) -> DynamicOperand {
    match operand {
        DynamicOperand::PropertyValue {
            selector_name,
            property_name,
            ..
        } => DynamicOperand::PropertyValue {
            selector_name: selector_name.clone(),
            property_name: property_name.clone(),
            property_type: None,
        },
        DynamicOperand::Length(inner) => DynamicOperand::Length(Box::new(copied_operand(inner))),
        DynamicOperand::LowerCase(inner) => {
            DynamicOperand::LowerCase(Box::new(copied_operand(inner)))
        }
        DynamicOperand::UpperCase(inner) => {
            DynamicOperand::UpperCase(Box::new(copied_operand(inner)))
        }
        DynamicOperand::First(inner) => DynamicOperand::First(Box::new(copied_operand(inner))),
        DynamicOperand::Coalesce(first, second) => DynamicOperand::Coalesce(
            Box::new(copied_operand(first)),
            Box::new(copied_operand(second)),
        ),
        DynamicOperand::NodeName(_)
        | DynamicOperand::NodeLocalName(_)
        | DynamicOperand::Path(_)
        | DynamicOperand::Score(_) => operand.clone(),
    }
}

/// `recomposeStatement`'s cut of the original statement, computed once:
/// the text up to and including the first ` WHERE ` of its upper-case
/// form, and from the first ` ORDER BY ` on.
struct Recomposer {
    /// The statement's UTF-16 units; empty when it has none (then each
    /// copy's own text stands in, `getStatement()`).
    original: Vec<u16>,
    /// `indexOf(" WHERE ") + 7` in the upper-case form.
    where_end: isize,
    /// `indexOf(" ORDER BY ")` in the upper-case form, when present.
    order_by: Option<usize>,
}

impl Recomposer {
    fn new(statement: &JavaText) -> Self {
        let original: Vec<u16> = statement.units().into_owned();
        let upper = to_upper_case_english(&original);
        let where_end = index_of(&upper, " WHERE ").map_or(-1, usize::cast_signed) + 7;
        Self {
            original,
            where_end,
            order_by: index_of(&upper, " ORDER BY "),
        }
    }

    /// `recomposeStatement(copy)`.
    fn recompose(&self, copy: &Query) -> Result<JavaText, QueryError> {
        let constraint = copy
            .constraint
            .as_ref()
            .expect("a member has a constraint")
            .java_text();
        if self.original.is_empty() {
            // `getStatement()` of an empty statement is the copy's text,
            // which the cut is then taken from.
            let own = Self::new(&copy.java_text());
            return own.cut(&constraint);
        }
        self.cut(&constraint)
    }

    fn cut(&self, constraint: &JavaText) -> Result<JavaText, QueryError> {
        let length = self.original.len();
        let end = usize::try_from(self.where_end).unwrap_or(0);
        if self.where_end < 0 || end > length {
            return Err(out_of_bounds(0, self.where_end, length));
        }
        let mut units = self.original[..end].to_vec();
        units.extend_from_slice(&constraint.units());
        if let Some(order_by) = self.order_by {
            if order_by > length {
                return Err(out_of_bounds(
                    order_by.cast_signed(),
                    length.cast_signed(),
                    length,
                ));
            }
            units.extend_from_slice(&self.original[order_by..]);
        }
        // A cut inside a surrogate pair leaves a lone half, which the
        // statement keeps.
        Ok(JavaText::from_units(&units))
    }
}

/// `String.substring`'s `StringIndexOutOfBoundsException`.
fn out_of_bounds(begin: isize, end: isize, length: usize) -> QueryError {
    QueryError::new(
        STRING_INDEX_OUT_OF_BOUNDS,
        format!("Range [{begin}, {end}) out of bounds for length {length}"),
    )
}

/// `String.indexOf` of an ASCII `needle` in UTF-16 units.
fn index_of(haystack: &[u16], needle: &str) -> Option<usize> {
    let needle: Vec<u16> = needle.encode_utf16().collect();
    haystack
        .windows(needle.len())
        .position(|window| window == needle.as_slice())
}

/// `String.toUpperCase(Locale.ENGLISH)` over UTF-16, code point by code
/// point: a full mapping of the regex module's casing table (the JDK's
/// special upper-case mappings), else `Character.toUpperCase(int)`; an
/// unpaired surrogate stays.
fn to_upper_case_english(units: &[u16]) -> Vec<u16> {
    static SPECIAL: std::sync::OnceLock<HashMap<u32, Vec<u32>>> = std::sync::OnceLock::new();
    let special = SPECIAL.get_or_init(|| {
        include_str!("../../../regex/data/casing.txt")
            .lines()
            .filter_map(|line| {
                let mut fields = line
                    .split(' ')
                    .map(|field| u32::from_str_radix(field, 16).unwrap_or(0));
                Some((fields.next()?, fields.collect()))
            })
            .collect()
    });
    let mut out = Vec::with_capacity(units.len());
    for decoded in char::decode_utf16(units.iter().copied()) {
        let point = match decoded {
            Ok(character) => u32::from(character),
            Err(error) => {
                out.push(error.unpaired_surrogate());
                continue;
            }
        };
        let simple = [character::to_upper_case(point)];
        let mapped = special.get(&point).map_or(&simple[..], Vec::as_slice);
        for &point in mapped {
            if let Some(character) = char::from_u32(point) {
                let mut buffer = [0_u16; 2];
                out.extend_from_slice(character.encode_utf16(&mut buffer));
            }
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::NodeState;
    use crate::content::property::PropertyType;
    use crate::query::language::sql2::{Dialect, ParseOptions, parse};
    use crate::writer::content_edit::fixture::{Node as FixtureNode, write, writer};

    fn parse_query(statement: &str) -> Query {
        let types = FixtureNode::typed("rep:NodeTypes").child(
            "nt:base",
            FixtureNode::typed("rep:NodeType")
                .prop("jcr:nodeTypeName", PropertyType::Name, "nt:base")
                .boolean("jcr:isMixin", false)
                .names("rep:namedSingleValuedProperties", &["jcr:primaryType"]),
        );
        let root = FixtureNode::typed("rep:root").child(
            "jcr:system",
            FixtureNode::typed("rep:system").child("jcr:nodeTypes", types),
        );
        let mut w = writer();
        let head = write(&mut w, &root);
        let segments = w.finish().unwrap();
        let state = NodeState::new(&segments, head);
        let units: Vec<u16> = statement.encode_utf16().collect();
        let options = ParseOptions {
            dialect: Dialect::Sql2,
            allow_literals: true,
        };
        match parse(&units, options, &state).expect(statement) {
            Statement::Query(query) => query,
            Statement::Union(_) => panic!("unexpected union: {statement}"),
        }
    }

    #[test]
    fn add_to_union_list_bounds_exponential_step_blowup() {
        fn flatten_and(constraint: Constraint, out: &mut Vec<Constraint>) {
            match constraint {
                Constraint::And(children) => {
                    for child in children {
                        flatten_and(child, out);
                    }
                }
                other => out.push(other),
            }
        }

        let factor = "([a] = 1 or ([a] = 1 and [a] = 1))";
        let mut factors = vec![factor; 30];
        factors.push("([b] = 1 or [b] = 2)");
        let sql = format!("select * from [nt:base] where {}", factors.join(" and "));
        let mut parsed = parse_query(&sql);

        let start = std::time::Instant::now();
        // Left-deep binary `AND` from SQL-2 parsing hits `MAX_UNION_EXPANSION_STEPS`
        // at an inner `AND` (`Oversized`), which its parent `AND` turns into `Ok(None)`.
        assert!(alternative(&parsed, &Settings::IMAGE).unwrap().is_none());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "left-deep union expansion took {:?}",
            start.elapsed()
        );

        // Flatten the `AND` spine into one 31-child `Constraint::And`: hits the
        // step cap directly in `add_to_union_list` and returns `STACK_DEPTH`.
        let mut flat = Vec::new();
        flatten_and(parsed.constraint.take().unwrap(), &mut flat);
        parsed.constraint = Some(Constraint::And(flat));

        let start = std::time::Instant::now();
        let err = alternative(&parsed, &Settings::IMAGE).unwrap_err();
        assert_eq!(err.refusal, Some(STACK_DEPTH));
        assert!(
            err.message.lossy().contains("expansion budget exceeded"),
            "{err}"
        );
        assert!(
            start.elapsed() < std::time::Duration::from_secs(15),
            "flat union expansion took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn pure_and_spine_skips_flattening_every_prefix() {
        on_sized_thread(|| {
            let terms: Vec<_> = (0..4_000).map(|i| format!("[p{i}] = 1")).collect();
            let parsed = parse_query(&format!(
                "select * from [nt:base] where {}",
                terms.join(" and ")
            ));
            let mut conversion = Conversion::new(&Settings::IMAGE);
            let members = conversion
                .convert(parsed.constraint.as_ref().unwrap())
                .unwrap();
            assert!(matches!(members, Members::NoOr));
            assert_eq!(conversion.flattened_nodes, 0);
            Ok(())
        })
        .expect("sized thread succeeds");
    }

    #[test]
    fn collapsed_union_still_exposes_or_to_parent_and() {
        let parsed = parse_query(
            "select * from [nt:base] where ([a] = 1 or [a] = 1) and ([b] = 1 or [b] = 1) and [c] = 1",
        );
        let mut conversion = Conversion::new(&Settings::IMAGE);
        let result = conversion
            .convert(parsed.constraint.as_ref().unwrap())
            .unwrap();
        assert!(matches!(result, Members::Empty));
    }

    #[test]
    fn deep_and_spine_with_wide_or_refuses_before_copying() {
        crate::query::engine::normalise::on_sized_thread(|| {
            let and_terms: Vec<String> = (1..=2_998).map(|i| format!("[p{i}] = 1")).collect();
            let or_terms: Vec<String> = (1..=1_000).map(|i| format!("[q{i}] = 1")).collect();
            let sql = format!(
                "select * from [nt:base] where ({}) and ({})",
                and_terms.join(" and "),
                or_terms.join(" or ")
            );
            let parsed = parse_query(&sql);

            // The SQL is small, but copying the same AND into all 1,000
            // branches would materialise nearly six million constraint nodes.
            let err = alternative(&parsed, &Settings::IMAGE).unwrap_err();
            assert_eq!(err.refusal, Some("R-query-heap"));
            Ok(())
        })
        .expect("sized thread succeeds");
    }

    #[test]
    fn aggregate_budget_includes_metadata_and_recomposed_text() {
        use crate::query::model::ast::{Ordering, Source};

        let base = left_deep_in_query(400, 1);
        let long = "x".repeat(180_000);
        let check = |query: &Query| {
            let err = alternative(query, &Settings::IMAGE).unwrap_err();
            assert_eq!(err.refusal, Some("R-query-heap"));
        };

        let mut columns = base.clone();
        columns.columns[0].column_name = long.as_str().into();
        check(&columns);

        let mut source = base.clone();
        let Source::Selector(selector) = &mut source.source else {
            unreachable!()
        };
        selector.primary_types.insert(long.clone());
        check(&source);

        let mut order = base.clone();
        order.orderings.push(Ordering {
            operand: DynamicOperand::NodeName(long.clone()),
            descending: false,
        });
        check(&order);

        let mut options = base.clone();
        options.options.prefetch.push(long.clone());
        check(&options);

        let mut text = base;
        text.statement = format!("select * from [nt:base] /*{long}*/ where [p] = 1").into();
        check(&text);
        text.statement =
            format!("select * from [nt:base] where [p] = 1 order by [p] /*{long}*/").into();
        check(&text);
    }

    #[test]
    fn deep_not_alternative_completes_linearly() {
        use crate::query::model::ast::{Operator, StaticOperand, work};
        use crate::query::model::values::{PropertyValue, Value};

        on_sized_thread(|| {
            // Deep nested NOT(...) with Conversion::tree_hash + alternative.
            let leaf = Constraint::Comparison {
                operand1: DynamicOperand::PropertyValue {
                    selector_name: "nt:base".into(),
                    property_name: "p".into(),
                    property_type: None,
                },
                operator: Operator::Equal,
                operand2: StaticOperand::Literal(PropertyValue::single(
                    PropertyType::Long,
                    Value::Long(1),
                )),
            };
            let mut deep_not = leaf.clone();
            for _ in 0..2_000 {
                deep_not = Constraint::Not(Box::new(deep_not));
            }
            assert_eq!(deep_not.java_hash_code(), deep_not.java_text().hash_code());

            let mut not_query = parse_query("select * from [nt:base] where [a] = 1 or [b] = 2");
            not_query.constraint = Some(Constraint::Or(vec![deep_not, leaf]));
            work::take();
            let not_alt =
                alternative(&not_query, &Settings::IMAGE)?.expect("deep NOT OR produces union");
            let ops_not = work::take();
            assert!(ops_not < 20_000, "unexpected work for deep NOT: {ops_not}");
            assert!(matches!(not_alt, Statement::Union(_)));
            Ok(())
        })
        .expect("sized thread succeeds");
    }

    fn union_branch_count(statement: &Statement) -> usize {
        let mut count = 1usize;
        let mut cursor = statement;
        while let Statement::Union(union) = cursor {
            count += 1;
            cursor = &union.right;
        }
        count
    }

    fn left_deep_in_query(terms: usize, operands_per_in: usize) -> Query {
        use crate::query::model::values::{PropertyValue, Value};

        let prop = DynamicOperand::PropertyValue {
            selector_name: "nt:base".into(),
            property_name: "a".into(),
            property_type: None,
        };
        let make_in = |idx: usize| -> Constraint {
            let base = (idx * operands_per_in) as i64;
            let operand2 = (0..operands_per_in)
                .map(|offset| {
                    StaticOperand::Literal(PropertyValue::single(
                        PropertyType::Long,
                        Value::Long(base + offset as i64),
                    ))
                })
                .collect();
            Constraint::In {
                operand1: prop.clone(),
                operand2,
            }
        };
        let mut expr = make_in(0);
        for idx in 1..terms {
            expr = Constraint::Or(vec![expr, make_in(idx)]);
        }
        let mut parsed = parse_query("select * from [nt:base] where [a] = 0");
        parsed.constraint = Some(expr);
        parsed
    }

    #[test]
    fn left_deep_in_or_chain_completes_quickly_without_cubic_blowup() {
        // 500 distinct IN terms on the same property (50 operands each) stay within
        // the work budget and convert to a 500-branch union without copying or
        // operand cloning.
        let small = left_deep_in_query(500, 50);
        let started_small = std::time::Instant::now();
        let union = alternative(&small, &Settings::IMAGE)
            .expect("500-term IN OR stays within work budget")
            .expect("produces a union");
        assert!(
            started_small.elapsed() < std::time::Duration::from_secs(2),
            "500-term left-deep IN OR took {:?}",
            started_small.elapsed()
        );
        assert_eq!(union_branch_count(&union), 500);

        // 2,000 distinct IN terms on the same property (50 operands each): completes
        // quickly without O(N^3 * M) blowup and stops cleanly at the work budget.
        let large = left_deep_in_query(2_000, 50);
        let started_large = std::time::Instant::now();
        let err = alternative(&large, &Settings::IMAGE).unwrap_err();
        assert_eq!(err.refusal, Some(STACK_DEPTH));
        assert!(
            started_large.elapsed() < std::time::Duration::from_secs(2),
            "2000-term left-deep IN OR took {:?}",
            started_large.elapsed()
        );
    }

    #[test]
    fn crafted_hash_colliding_or_chain_returns_stack_depth() {
        use crate::query::model::ast::Operator;
        use crate::query::model::values::{PropertyValue, Value};

        let prop = DynamicOperand::PropertyValue {
            selector_name: "nt:base".into(),
            property_name: "a".into(),
            property_type: None,
        };
        // `"Aa".hashCode() == "BB".hashCode()`, so 2^11 = 2,048 distinct 22-char
        // strings share the exact same Java String hash and Constraint hash.
        let make_colliding_comparison = |bits: usize| -> Constraint {
            let mut literal = String::with_capacity(22);
            for bit in 0..11 {
                literal.push_str(if (bits >> bit) & 1 == 0 { "Aa" } else { "BB" });
            }
            Constraint::Comparison {
                operand1: prop.clone(),
                operator: Operator::Equal,
                operand2: StaticOperand::Literal(PropertyValue::single(
                    PropertyType::String,
                    Value::String(literal.into()),
                )),
            }
        };

        let first = make_colliding_comparison(0);
        let second = make_colliding_comparison(1);
        assert_eq!(first.java_hash_code(), second.java_hash_code());

        let mut expr = first;
        for idx in 1..2_000 {
            expr = Constraint::Or(vec![expr, make_colliding_comparison(idx)]);
        }
        let mut parsed = parse_query("select * from [nt:base] where [a] = 'x'");
        parsed.constraint = Some(expr);

        let started = std::time::Instant::now();
        let err = alternative(&parsed, &Settings::IMAGE).unwrap_err();
        assert_eq!(err.refusal, Some(STACK_DEPTH));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "hash-colliding OR chain took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn colliding_long_in_properties_exhaust_comparison_budget() {
        use crate::query::model::values::{PropertyValue, Value};

        let padding = "x".repeat(16_384);
        let values = [1, 2].map(|value| {
            StaticOperand::Literal(PropertyValue::single(
                PropertyType::Long,
                Value::Long(value),
            ))
        });
        let terms: Vec<Constraint> = (0..80)
            .map(|bits| {
                // Equal-length Aa/BB pairs give distinct properties the same Java hash.
                let mut property_name = padding.clone();
                for bit in 0..7 {
                    property_name.push_str(if (bits >> bit) & 1 == 0 { "Aa" } else { "BB" });
                }
                Constraint::In {
                    operand1: DynamicOperand::PropertyValue {
                        selector_name: "nt:base".into(),
                        property_name: property_name.into(),
                        property_type: None,
                    },
                    operand2: values.to_vec(),
                }
            })
            .collect();
        assert_eq!(terms[0].java_hash_code(), terms[1].java_hash_code());

        let mut query = parse_query("select * from [nt:base] where [guard] = 1");
        let guard = query.constraint.take().unwrap();
        query.constraint = Some(Constraint::Or(terms.clone()));
        let direct = alternative(&query, &Settings::IMAGE).unwrap_err();
        assert_eq!(direct.refusal, Some(STACK_DEPTH));

        query.constraint = Some(Constraint::Or(
            terms
                .into_iter()
                .map(|term| Constraint::And(vec![term, guard.clone()]))
                .collect(),
        ));
        let nested = alternative(&query, &Settings::IMAGE).unwrap_err();
        assert_eq!(nested.refusal, Some(STACK_DEPTH));
    }

    #[test]
    fn in_set_signature_deduplicates_reordered_and_duplicate_operands() {
        let parsed = parse_query(
            "select * from [nt:base] where \
             ([a] in(1, 2, 1) and [b] = 1) or \
             ([a] in(2, 1) and [b] = 1) or \
             ([a] in(1, 3) and [b] = 1)",
        );
        let union = alternative(&parsed, &Settings::IMAGE)
            .expect("normalises cleanly")
            .expect("produces a union");
        assert_eq!(union_branch_count(&union), 2);
    }

    fn colliding_literal(bits: usize, pairs: usize, suffix: &str) -> StaticOperand {
        use crate::query::model::values::{PropertyValue, Value};

        let mut literal = String::with_capacity(pairs * 2 + suffix.len());
        for bit in 0..pairs {
            literal.push_str(if (bits >> bit) & 1 == 0 { "Aa" } else { "BB" });
        }
        literal.push_str(suffix);
        StaticOperand::Literal(PropertyValue::single(
            PropertyType::String,
            Value::String(literal.into()),
        ))
    }

    #[test]
    fn colliding_5000_element_in_list_refuses_in_alternative() {
        let prop = DynamicOperand::PropertyValue {
            selector_name: "nt:base".into(),
            property_name: "a".into(),
            property_type: None,
        };
        let values: Vec<StaticOperand> = (0..5_000)
            .map(|bits| colliding_literal(bits, 13, ""))
            .collect();
        let big_in = Constraint::In {
            operand1: prop.clone(),
            operand2: values,
        };
        let other = Constraint::Comparison {
            operand1: prop,
            operator: crate::query::model::ast::Operator::Equal,
            operand2: colliding_literal(0, 1, ""),
        };

        let mut or_query = parse_query("select * from [nt:base] where [a] = 'x'");
        or_query.constraint = Some(Constraint::Or(vec![big_in.clone(), other.clone()]));
        let started = std::time::Instant::now();
        let err = alternative(&or_query, &Settings::IMAGE).unwrap_err();
        assert_eq!(err.refusal, Some(STACK_DEPTH));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "5000-element colliding IN in OR took {:?}",
            started.elapsed()
        );

        let mut and_or_query = parse_query("select * from [nt:base] where [a] = 'x'");
        and_or_query.constraint = Some(Constraint::And(vec![
            Constraint::Or(vec![big_in, other.clone()]),
            other,
        ]));
        let started_and = std::time::Instant::now();
        let err_and = alternative(&and_or_query, &Settings::IMAGE).unwrap_err();
        assert_eq!(err_and.refusal, Some(STACK_DEPTH));
        assert!(
            started_and.elapsed() < std::time::Duration::from_secs(2),
            "5000-element colliding IN under AND took {:?}",
            started_and.elapsed()
        );
    }

    #[test]
    fn equal_size_colliding_in_subsets_in_or_reject_in_o1_via_strong_header() {
        let prop = DynamicOperand::PropertyValue {
            selector_name: "nt:base".into(),
            property_name: "a".into(),
            property_type: None,
        };
        // 120 distinct 16-element subsets drawn from `("Aa"|"BB")^13` (all 2^13
        // strings share the same 32-bit Java hashCode), plus 1 reordered duplicate
        // of subset 0.
        let mut terms: Vec<Constraint> = (0..120)
            .map(|subset_idx| {
                let start = subset_idx * 16;
                let operand2 = (start..start + 16)
                    .map(|bits| colliding_literal(bits, 13, ""))
                    .collect();
                Constraint::In {
                    operand1: prop.clone(),
                    operand2,
                }
            })
            .collect();
        let duplicate = Constraint::In {
            operand1: prop,
            operand2: (0..16)
                .rev()
                .map(|bits| colliding_literal(bits, 13, ""))
                .collect(),
        };
        terms.push(duplicate);

        let mut expr = terms.remove(0);
        for term in terms {
            expr = Constraint::Or(vec![expr, term]);
        }
        let mut parsed = parse_query("select * from [nt:base] where [a] = 'x'");
        parsed.constraint = Some(expr);

        let started = std::time::Instant::now();
        let union = alternative(&parsed, &Settings::IMAGE)
            .expect("normalises cleanly")
            .expect("produces a union");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "equal-size colliding IN subsets took {:?}",
            started.elapsed()
        );
        assert_eq!(union_branch_count(&union), 120);
    }

    #[test]
    fn colliding_large_literal_comparisons_in_or_and_and_refuse_quickly() {
        let prop_a = DynamicOperand::PropertyValue {
            selector_name: "nt:base".into(),
            property_name: "a".into(),
            property_type: None,
        };
        let prop_b = DynamicOperand::PropertyValue {
            selector_name: "nt:base".into(),
            property_name: "b".into(),
            property_type: None,
        };
        let padding = "x".repeat(50_000);
        let make_cmp = |bits: usize| Constraint::Comparison {
            operand1: prop_a.clone(),
            operator: crate::query::model::ast::Operator::Equal,
            operand2: colliding_literal(bits, 10, &padding),
        };
        let guard = Constraint::Comparison {
            operand1: prop_b,
            operator: crate::query::model::ast::Operator::Equal,
            operand2: colliding_literal(0, 1, ""),
        };
        assert_eq!(make_cmp(0).java_hash_code(), make_cmp(1).java_hash_code());

        // Colliding large literals in OR.
        let or_terms: Vec<Constraint> = (0..200).map(make_cmp).collect();
        let mut or_query = parse_query("select * from [nt:base] where [a] = 'x'");
        or_query.constraint = Some(Constraint::Or(or_terms.clone()));
        let started_or = std::time::Instant::now();
        let err_or = alternative(&or_query, &Settings::IMAGE).unwrap_err();
        assert_eq!(err_or.refusal, Some(STACK_DEPTH));
        assert!(
            err_or
                .message
                .lossy()
                .contains("conversion work budget exceeded"),
            "{err_or}"
        );
        assert!(started_or.elapsed() < std::time::Duration::from_secs(2));

        // Colliding large-literal AND terms inside OR (`convert_and` -> `Empty` -> `Or`).
        let and_in_or: Vec<Constraint> = or_terms
            .into_iter()
            .map(|c| Constraint::And(vec![c, guard.clone()]))
            .collect();
        let mut and_query = parse_query("select * from [nt:base] where [a] = 'x'");
        and_query.constraint = Some(Constraint::Or(and_in_or));
        let started_and = std::time::Instant::now();
        let err_and = alternative(&and_query, &Settings::IMAGE).unwrap_err();
        assert_eq!(err_and.refusal, Some(STACK_DEPTH));
        assert!(started_and.elapsed() < std::time::Duration::from_secs(2));
    }
}
