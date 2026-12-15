use std::collections::HashMap;

use crate::java::unicode::character;
use crate::query::QueryError;
use crate::query::model::ast::{
    Constraint, DynamicOperand, JavaString, Ordering, Query, Statement, Union,
};
use crate::query::model::values::JavaText;

use super::{Key, budget};

/// `java.lang.StringIndexOutOfBoundsException`.
const STRING_INDEX_OUT_OF_BOUNDS: &str = "java.lang.StringIndexOutOfBoundsException";

/// The union of `query`'s copies, one per member constraint.
pub(super) fn build(query: &Query, members: Vec<Key<'_>>) -> Result<Statement, QueryError> {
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
pub(super) fn copied_constraint(constraint: &Constraint) -> Constraint {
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
        include_str!("../../../../regex/data/casing.txt")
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
