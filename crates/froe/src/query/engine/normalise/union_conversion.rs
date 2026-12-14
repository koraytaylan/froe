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

use std::collections::HashMap;
use std::rc::Rc;

use crate::java::unicode::character;
use crate::java_hash::{GenericJavaHashSet, JavaHashed, JavaLinkedHashSet};
use crate::query::QueryError;
use crate::query::model::ast::{
    Constraint, DynamicOperand, JavaString, Ordering, Query, Statement, Union,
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
/// members.
pub(crate) fn alternative(
    query: &Query,
    settings: &Settings,
) -> Result<Option<Statement>, QueryError> {
    let Some(constraint) = &query.constraint else {
        return Ok(None);
    };
    on_sized_thread(move || {
        let mut conversion = Conversion {
            settings,
            hashes: HashMap::new(),
        };
        let members = match conversion.convert(constraint) {
            Err(TooManyUnion) => return Ok(None),
            Ok(Members::Oversized) => {
                return Err(QueryError::refused(
                    STACK_DEPTH,
                    format!(
                        "the OR to UNION alternative has more than {MEMBER_LIMIT} queries, \
                         past the depth the image was measured to answer"
                    ),
                ));
            }
            Ok(Members::Kept(members)) => members,
        };
        if members.len() <= 1 {
            return Ok(None);
        }
        let constraints: Vec<Constraint> =
            members.iter().map(|key| key.node.to_constraint()).collect();
        build(query, constraints).map(Some)
    })
}

/// The union of `query`'s copies, one per member constraint.
fn build(query: &Query, members: Vec<Constraint>) -> Result<Statement, QueryError> {
    let recomposer = Recomposer::new(&query.statement);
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
            statement: query.statement.clone(),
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
    for constraint in members {
        if let Some(previous) = left.take() {
            right = Some(match right.take() {
                Some(right) => union(previous, right),
                None => Statement::Query(previous),
            });
        }
        left = Some(copy(constraint)?);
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

/// A conversion's set.
enum Members<'a> {
    /// The set in iteration order; empty for "no union".
    Kept(Vec<Key<'a>>),
    /// More than [`MEMBER_LIMIT`] distinct elements.
    Oversized,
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
    fn equals(&self, other: &Self) -> bool {
        match (self.and_items(), other.and_items()) {
            (Some(mine), Some(theirs)) => {
                mine.len() == theirs.len() && mine.iter().zip(&theirs).all(|(a, b)| a.equals(b))
            }
            (Some(_), None) | (None, Some(_)) => false,
            (None, None) => match (self, other) {
                (Self::Tree(mine), Self::Tree(theirs)) => mine.java_equals(theirs),
                _ => false,
            },
        }
    }
}

/// A set element: a node and its hash.
#[derive(Clone)]
struct Key<'a> {
    node: Node<'a>,
    hash: i32,
}

impl JavaHashed for Key<'_> {
    fn java_hash_code(&self) -> i32 {
        self.hash
    }

    fn java_equals(&self, other: &Self) -> bool {
        self.node.equals(&other.node)
    }
}

/// `addToUnionList`'s target.
struct Target<'a> {
    set: JavaLinkedHashSet<Key<'a>>,
    oversized: bool,
    steps: usize,
}

/// One `convertToUnion()` of a parsed constraint.
struct Conversion<'s> {
    settings: &'s Settings,
    /// The parsed constraints' hashes, by address.
    hashes: HashMap<*const Constraint, i32>,
}

impl Conversion<'_> {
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

    fn key<'a>(&mut self, node: Node<'a>) -> Key<'a> {
        let hash = match &node {
            Node::Tree(constraint) => self.tree_hash(constraint),
            Node::And(and) => and.hash,
        };
        Key { node, hash }
    }

    /// `new AndImpl(items)`.
    fn new_and<'a>(&mut self, items: Vec<Node<'a>>) -> Node<'a> {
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
    fn convert<'a>(&mut self, constraint: &'a Constraint) -> Result<Members<'a>, TooManyUnion> {
        match constraint {
            Constraint::Or(children) => self.convert_or(children),
            Constraint::And(children) => self.convert_and(constraint, children),
            _ => Ok(Members::Kept(Vec::new())),
        }
    }

    /// `OrImpl.convertToUnion()`.
    fn convert_or<'a>(&mut self, children: &'a [Constraint]) -> Result<Members<'a>, TooManyUnion> {
        let mut result = GenericJavaHashSet::new();
        let mut oversized = false;
        for child in children {
            let converted = self.convert(child)?;
            if oversized {
                continue;
            }
            match converted {
                Members::Kept(members) if members.is_empty() => {
                    result.insert(self.key(Node::Tree(child)));
                }
                Members::Kept(members) => {
                    result.add_all(members);
                }
                Members::Oversized => oversized = true,
            }
            if result.len() > MEMBER_LIMIT {
                oversized = true;
            }
            if oversized {
                result = GenericJavaHashSet::new();
            }
        }
        Ok(if oversized {
            Members::Oversized
        } else {
            Members::Kept(result.into_keys().collect())
        })
    }

    /// `AndImpl.convertToUnion()`.
    fn convert_and<'a>(
        &mut self,
        this: &'a Constraint,
        children: &'a [Constraint],
    ) -> Result<Members<'a>, TooManyUnion> {
        let mut union = JavaLinkedHashSet::new();
        // `nonUnion`: only whether it holds exactly one element matters.
        let mut non_union: Vec<Key<'a>> = Vec::new();
        for child in children {
            match self.convert(child)? {
                Members::Kept(members) if members.is_empty() => {
                    let key = self.key(Node::Tree(child));
                    if non_union.len() < 2
                        && !non_union
                            .iter()
                            .any(|old| old.hash == key.hash && key.java_equals(old))
                    {
                        non_union.push(key);
                    }
                }
                Members::Kept(members) => {
                    for member in members {
                        union.insert(member);
                    }
                    if union.len() > self.settings.max_union {
                        return Err(TooManyUnion);
                    }
                }
                // More than `MAX_UNION` at once.
                Members::Oversized => return Err(TooManyUnion),
            }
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
            return Ok(Members::Kept(result));
        }
        if !self.settings.sql2_optimisation_2 {
            return Ok(Members::Kept(Vec::new()));
        }
        let mut target = Target {
            set: JavaLinkedHashSet::new(),
            oversized: false,
            steps: 0,
        };
        self.add_to_union_list(Node::Tree(this), &mut target);
        if target.oversized {
            return Ok(Members::Oversized);
        }
        Ok(Members::Kept(if target.set.len() == 1 {
            Vec::new()
        } else {
            target.set.into_keys().collect()
        }))
    }

    /// `AndImpl.addToUnionList(target)` of the `AND` `this`.
    fn add_to_union_list<'a>(&mut self, this: Node<'a>, target: &mut Target<'a>) {
        if target.oversized {
            return;
        }
        target.steps += 1;
        if target.steps > MAX_UNION_EXPANSION_STEPS {
            target.oversized = true;
            target.set = JavaLinkedHashSet::new();
            return;
        }
        let and = self.pull_or_right(&this);
        let items = and.and_items().expect("an AND");
        let (last, first) = items.split_last().expect("an AND has children");
        if let Some(children) = last.or_children() {
            let mut seen = JavaLinkedHashSet::new();
            for child in children {
                // An equal child adds what the first one added.
                if !seen.insert(self.key(Node::Tree(child))) {
                    continue;
                }
                let mut members = first.to_vec();
                members.push(Node::Tree(child));
                let and = self.new_and(members);
                self.add_to_union_list(and, target);
                if target.oversized {
                    return;
                }
            }
            return;
        }
        let key = self.key(this);
        target.set.insert(key);
        if target.set.len() > MEMBER_LIMIT {
            target.oversized = true;
            target.set = JavaLinkedHashSet::new();
        }
    }

    /// `AndImpl.pullOrRight()`: `this` when its last child is an `OR` or
    /// no other `OR` is found; otherwise a new `AND` of the flattened
    /// children (`getAllAndConditions`) with the first `OR` among all but
    /// the last moved last.
    fn pull_or_right<'a>(&mut self, this: &Node<'a>) -> Node<'a> {
        let items = this.and_items().expect("an AND");
        if items.last().and_then(Node::or_children).is_some() {
            return this.clone();
        }
        let mut all = Vec::new();
        let mut pending: Vec<Node<'a>> = items.into_iter().rev().collect();
        while let Some(node) = pending.pop() {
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
            start.elapsed() < std::time::Duration::from_secs(15),
            "flat union expansion took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn deep_and_spine_with_wide_or_alternative_and_deep_not_complete_linearly() {
        use crate::query::model::ast::{Operator, StaticOperand, work};
        use crate::query::model::values::{PropertyValue, Value};

        crate::query::engine::normalise::on_sized_thread(|| {
            let and_terms: Vec<String> = (1..=2_998).map(|i| format!("[p{i}] = 1")).collect();
            let or_terms: Vec<String> = (1..=1_000).map(|i| format!("[q{i}] = 1")).collect();
            let sql = format!(
                "select * from [nt:base] where ({}) and ({})",
                and_terms.join(" and "),
                or_terms.join(" or ")
            );
            let parsed = parse_query(&sql);

            work::take();
            let started = std::time::Instant::now();
            let alt = alternative(&parsed, &Settings::IMAGE)?.expect("produces a union");
            let elapsed = started.elapsed();
            let ops = work::take();
            assert!(
                elapsed < std::time::Duration::from_secs(15),
                "deep AND + wide OR alternative took {elapsed:?}"
            );
            assert!(ops <= 6_500_000, "unexpected quadratic work: {ops} ops");

            // Count union branches (right-nested Union(left, right)) and spot-check
            // exact java_text()/java_hash_code() parity on the recomposed constraint.
            let mut count = 1usize;
            let mut cursor = &alt;
            let mut sample_constraint = None;
            while let Statement::Union(union) = cursor {
                count += 1;
                if let Statement::Query(left) = &union.left
                    && sample_constraint.is_none()
                {
                    sample_constraint = left.constraint.as_ref();
                }
                cursor = &union.right;
            }
            assert_eq!(count, 1_000);
            let sample = sample_constraint.expect("branch constraint");
            let not_sample = Constraint::Not(Box::new(sample.clone()));
            assert_eq!(
                not_sample.java_hash_code(),
                not_sample.java_text().hash_code()
            );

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
            let started_not = std::time::Instant::now();
            let not_alt =
                alternative(&not_query, &Settings::IMAGE)?.expect("deep NOT OR produces union");
            let ops_not = work::take();
            assert!(started_not.elapsed() < std::time::Duration::from_secs(2));
            assert!(ops_not < 20_000, "unexpected work for deep NOT: {ops_not}");
            assert!(matches!(not_alt, Statement::Union(_)));
            Ok(())
        })
        .expect("sized thread succeeds");
    }
}
