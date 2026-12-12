//! Every AST node's text (QL §9) and Oak's `hashCode`/`equals` for the
//! nodes that hash by it.
//!
//! The texts are the `toString()` of the `oak-core` `query/ast/` classes
//! and of `QueryImpl`/`UnionQueryImpl` (Apache Jackrabbit Oak 1.90.0, read
//! at the tag). They are `EXPLAIN`'s statement, a union branch's
//! recomposed statement (QE §2.2), and the key `ConstraintImpl.hashCode()`
//! and `DynamicOperandImpl.hashCode()` hash (`toString().hashCode()`).
//!
//! **UTF-16.** Oak builds these texts by concatenation, `quote`'s
//! `replaceAll("]", "]]")` and `escapeStringLiteral`'s
//! `replace("'", "''")`; none of them splits a surrogate pair, so a text
//! holds a lone surrogate only where a name or value it is built from
//! does. The model holds those as `String`s, and the hashes below run over
//! the rendered text's UTF-16 units (`String.hashCode`), as Java's do.
//!
//! A [`FullTextExpression`](super::FullTextExpression) has no `Display`:
//! `FullTextSearchImpl` prints its static operand, not the parsed
//! expression, and the expression's own text is `text_form`
//! (`crate::query::language::fulltext`).

use std::fmt::{self, Display, Formatter, Write as _};

use crate::hashing::utf16_string_hash;
use crate::java_hash::{GenericJavaHashSet, JavaHashed};
use crate::query::model::values::PropertyType;
use crate::query::model::values::PropertyValue;
use crate::query::model::values::compare::internal_string;
use crate::query::model::values::conversion::{NO_STORE, Origin, cast, text};

use super::{
    Column, Constraint, DynamicOperand, Join, JoinCondition, JoinType, Operator, Ordering, Query,
    Selector, Source, Statement, StaticOperand, Union,
};

/// `AstElement.quote`: `[name]`, every `]` doubled.
fn quote(formatter: &mut Formatter<'_>, name: &str) -> fmt::Result {
    formatter.write_char('[')?;
    for (index, part) in name.split(']').enumerate() {
        if index > 0 {
            formatter.write_str("]]")?;
        }
        formatter.write_str(part)?;
    }
    formatter.write_char(']')
}

/// `[selector].[property]`.
fn quote_property(formatter: &mut Formatter<'_>, selector: &str, property: &str) -> fmt::Result {
    quote(formatter, selector)?;
    formatter.write_char('.')?;
    quote(formatter, property)
}

/// `AstElement.protect`: the text, in parentheses if it holds a space.
fn protect(formatter: &mut Formatter<'_>, constraint: &Constraint) -> fmt::Result {
    let text = constraint.to_string();
    if text.contains(' ') {
        write!(formatter, "({text})")
    } else {
        formatter.write_str(&text)
    }
}

/// `items` joined by `separator`.
fn join<T: Display>(formatter: &mut Formatter<'_>, items: &[T], separator: &str) -> fmt::Result {
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            formatter.write_str(separator)?;
        }
        write!(formatter, "{item}")?;
    }
    Ok(())
}

/// The ` order by …` tail of `QueryImpl`/`UnionQueryImpl`; Oak's
/// `orderings` is `null` without `ORDER BY` (the parser reads at least
/// one), which the model writes as an empty list.
fn order_by(formatter: &mut Formatter<'_>, orderings: &[Ordering]) -> fmt::Result {
    if orderings.is_empty() {
        return Ok(());
    }
    formatter.write_str(" order by ")?;
    join(formatter, orderings, ", ")
}

/// `PropertyType.nameFromValue(t).toLowerCase(Locale.ENGLISH)`.
fn lower_type_name(property_type: PropertyType) -> String {
    property_type.jcr_name().to_ascii_lowercase()
}

/// `QueryImpl.toString()`.
impl Display for Query {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str("select ")?;
        join(formatter, &self.columns, ", ")?;
        write!(formatter, " from {}", self.source)?;
        if let Some(constraint) = &self.constraint {
            write!(formatter, " where {constraint}")?;
        }
        order_by(formatter, &self.orderings)
    }
}

/// `UnionQueryImpl.toString()`: `<left> union [all ]<right>[ order by …]`.
/// Each side prints the copy of the orderings it was given as well.
impl Display for Union {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} union ", self.left)?;
        if self.all {
            formatter.write_str("all ")?;
        }
        write!(formatter, "{}", self.right)?;
        order_by(formatter, &self.orderings)
    }
}

/// The query's or the union's text.
impl Display for Statement {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Query(query) => query.fmt(formatter),
            Self::Union(union) => union.fmt(formatter),
        }
    }
}

/// `ColumnImpl.toString()` (`FacetColumnImpl` inherits it):
/// `[sel].[prop] as [col]`.
impl Display for Column {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        quote_property(formatter, &self.selector_name, &self.property_name)?;
        formatter.write_str(" as ")?;
        quote(formatter, &self.column_name)
    }
}

/// `OrderingImpl.toString()`: `operand + " " + order.name()`, the enum
/// constant's name (`ASCENDING`, `DESCENDING`), not its `asc`/`desc`.
impl Display for Ordering {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        let order = if self.descending {
            "DESCENDING"
        } else {
            "ASCENDING"
        };
        write!(formatter, "{} {order}", self.operand)
    }
}

/// `SelectorImpl`'s or `JoinImpl`'s text.
impl Display for Source {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Selector(selector) => selector.fmt(formatter),
            Self::Join(join) => join.fmt(formatter),
        }
    }
}

/// `SelectorImpl.toString()`: `[nodeTypeName] as [sel]`, the type node's
/// `jcr:nodeTypeName` (`NodeTypeInfo.getNodeTypeName()`), not the name as
/// written.
///
/// A `null` name (task 1375's F7b) is `quote(null)`'s
/// `NullPointerException` in Oak, which `Display` cannot raise; it prints
/// `null` instead. Oak reads this text only for a union's statement and
/// plan, after `getPlan()`, whose selector text fails first
/// (`engine::selection::explain`), so the stand-in is never shown.
impl Display for Selector {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match &self.node_type_name {
            Some(name) => quote(formatter, name)?,
            None => formatter.write_str("null")?,
        }
        formatter.write_str(" as ")?;
        quote(formatter, &self.selector_name)
    }
}

/// `JoinImpl.toString()`: `<left> <joinType> <right> on <condition>`.
impl Display for Join {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} {} {} on {}",
            self.left, self.join_type, self.right, self.condition
        )
    }
}

/// `JoinType.toString()`: its `name`.
impl Display for JoinType {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Inner => "inner join",
            Self::LeftOuter => "left outer join",
            Self::RightOuter => "right outer join",
        })
    }
}

/// The `toString()` of the `*JoinConditionImpl` classes.
impl Display for JoinCondition {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Equi {
                selector1,
                property1,
                selector2,
                property2,
            } => {
                quote_property(formatter, selector1, property1)?;
                formatter.write_str(" = ")?;
                quote_property(formatter, selector2, property2)
            }
            // `selector2Path` is printed when non-null; the parser always
            // supplies one (`.` by default).
            Self::SameNode {
                selector1,
                selector2,
                selector2_path,
            } => {
                formatter.write_str("issamenode(")?;
                quote(formatter, selector1)?;
                formatter.write_str(", ")?;
                quote(formatter, selector2)?;
                formatter.write_str(", ")?;
                quote(formatter, selector2_path)?;
                formatter.write_char(')')
            }
            Self::ChildNode { child, parent } => {
                selector_pair(formatter, "ischildnode(", child, parent)
            }
            Self::DescendantNode {
                descendant,
                ancestor,
            } => selector_pair(formatter, "isdescendantnode(", descendant, ancestor),
        }
    }
}

/// `<function>([first], [second])`.
fn selector_pair(
    formatter: &mut Formatter<'_>,
    function: &str,
    first: &str,
    second: &str,
) -> fmt::Result {
    formatter.write_str(function)?;
    quote(formatter, first)?;
    formatter.write_str(", ")?;
    quote(formatter, second)?;
    formatter.write_char(')')
}

/// The `toString()` of the `ConstraintImpl` subclasses.
/// A test-only, deterministic measure of the normaliser's work: one tick
/// per constraint printed, hashed or compared, so a test can bound the
/// work a statement takes instead of the time (which load changes).
#[cfg(test)]
pub(crate) mod work {
    use std::cell::Cell;

    thread_local! {
        static TICKS: Cell<u64> = const { Cell::new(0) };
    }

    /// Counts one operation on this thread.
    pub(crate) fn tick() {
        TICKS.with(|ticks| ticks.set(ticks.get() + 1));
    }

    /// Adds `count` operations done for this thread elsewhere.
    pub(crate) fn add(count: u64) {
        TICKS.with(|ticks| ticks.set(ticks.get() + count));
    }

    /// This thread's operations so far, reset to none.
    pub(crate) fn take() -> u64 {
        TICKS.with(|ticks| ticks.replace(0))
    }
}

impl Display for Constraint {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        #[cfg(test)]
        work::tick();
        match self {
            // `AndImpl` prints a lone child unprotected; `OrImpl` has no
            // such case.
            Self::And(children) if children.len() == 1 => children[0].fmt(formatter),
            Self::And(children) => protected_list(formatter, children, " and "),
            Self::Or(children) => protected_list(formatter, children, " or "),
            Self::Not(child) => {
                formatter.write_str("not ")?;
                protect(formatter, child)
            }
            Self::Comparison {
                operand1,
                operator,
                operand2,
            } => write!(formatter, "{operand1} {operator} {operand2}"),
            Self::In { operand1, operand2 } => {
                write!(formatter, "{operand1} in(")?;
                join(formatter, operand2, ", ")?;
                formatter.write_char(')')
            }
            Self::PropertyExistence {
                selector_name,
                property_name,
            } => {
                quote_property(formatter, selector_name, property_name)?;
                formatter.write_str(" is not null")
            }
            Self::PropertyInexistence {
                selector_name,
                property_name,
            } => {
                quote_property(formatter, selector_name, property_name)?;
                formatter.write_str(" is null")
            }
            Self::FullTextSearch {
                selector_name,
                relative_path,
                property_name,
                expression,
                negated,
            } => {
                // `NotFullTextSearchImpl`: `"not " + super.toString()`.
                if *negated {
                    formatter.write_str("not ")?;
                }
                formatter.write_str("contains(")?;
                quote(formatter, selector_name)?;
                formatter.write_char('.')?;
                let name = property_name.as_deref().unwrap_or("*");
                match relative_path {
                    Some(path) => quote(formatter, &format!("{path}/{name}"))?,
                    None => quote(formatter, name)?,
                }
                write!(formatter, ", {expression})")
            }
            Self::SameNode {
                selector_name,
                path,
            } => selector_pair(formatter, "issamenode(", selector_name, path),
            Self::ChildNode {
                selector_name,
                path,
            } => selector_pair(formatter, "ischildnode(", selector_name, path),
            Self::DescendantNode {
                selector_name,
                path,
            } => selector_pair(formatter, "isdescendantnode(", selector_name, path),
            Self::Spellcheck {
                selector_name,
                expression,
            } => selector_and_operand(formatter, "spellcheck(", selector_name, expression),
            Self::Suggest {
                selector_name,
                expression,
            } => selector_and_operand(formatter, "suggest(", selector_name, expression),
            // The property name follows the quoted selector unquoted.
            Self::Similar {
                selector_name,
                property_name,
                path_expression,
            } => {
                formatter.write_str("similar(")?;
                quote(formatter, selector_name)?;
                if let Some(property) = property_name {
                    write!(formatter, ".{property}")?;
                }
                write!(formatter, ", {path_expression})")
            }
            Self::Native {
                selector_name,
                language,
                expression,
            } => {
                formatter.write_str("native(")?;
                quote(formatter, selector_name)?;
                formatter.write_str(", ")?;
                quote(formatter, language)?;
                write!(formatter, ", {expression})")
            }
        }
    }
}

/// The children, each `protect`ed, joined by `separator`.
fn protected_list(
    formatter: &mut Formatter<'_>,
    children: &[Constraint],
    separator: &str,
) -> fmt::Result {
    for (index, child) in children.iter().enumerate() {
        if index > 0 {
            formatter.write_str(separator)?;
        }
        protect(formatter, child)?;
    }
    Ok(())
}

/// `<function>([sel], <operand>)`.
fn selector_and_operand(
    formatter: &mut Formatter<'_>,
    function: &str,
    selector: &str,
    operand: &StaticOperand,
) -> fmt::Result {
    formatter.write_str(function)?;
    quote(formatter, selector)?;
    write!(formatter, ", {operand})")
}

/// `Operator.toString()`: its `name`.
impl Display for Operator {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::GreaterThan => ">",
            Self::GreaterOrEqual => ">=",
            Self::LessThan => "<",
            Self::LessOrEqual => "<=",
            Self::Like => "like",
        })
    }
}

/// The `toString()` of the `DynamicOperandImpl` subclasses.
impl Display for DynamicOperand {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::PropertyValue {
                selector_name,
                property_name,
                property_type,
            } => match property_type {
                // `UNDEFINED` prints the plain property.
                None => quote_property(formatter, selector_name, property_name),
                Some(property_type) => {
                    formatter.write_str("property(")?;
                    quote_property(formatter, selector_name, property_name)?;
                    write!(formatter, ", '{}')", lower_type_name(*property_type))
                }
            },
            Self::Length(operand) => write!(formatter, "length({operand})"),
            Self::NodeName(selector) => selector_function(formatter, "name(", selector),
            Self::NodeLocalName(selector) => selector_function(formatter, "localname(", selector),
            Self::Path(selector) => selector_function(formatter, "path(", selector),
            Self::Score(selector) => selector_function(formatter, "score(", selector),
            Self::LowerCase(operand) => write!(formatter, "lower({operand})"),
            Self::UpperCase(operand) => write!(formatter, "upper({operand})"),
            Self::Coalesce(first, second) => write!(formatter, "coalesce({first}, {second})"),
            Self::First(operand) => write!(formatter, "first({operand})"),
        }
    }
}

/// `<function>([sel])`.
fn selector_function(formatter: &mut Formatter<'_>, function: &str, selector: &str) -> fmt::Result {
    formatter.write_str(function)?;
    quote(formatter, selector)?;
    formatter.write_char(')')
}

/// The `toString()` of the `StaticOperandImpl` subclasses.
///
/// A pending [`StaticOperand::Cast`] prints as the literal its conversion
/// gives, which is what Oak's parser holds (it converts at once). One that
/// cannot convert never reaches a text in Oak (the parser throws); froe
/// prints its operand, as its hash does ([`StaticOperand`]'s `JavaHashed`).
impl Display for StaticOperand {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Literal(value) => write_literal(formatter, value),
            Self::BindVariable(name) => write!(formatter, "${name}"),
            Self::Cast { value, target } => match cast(value, *target) {
                Ok(converted) => write_literal(formatter, &converted),
                Err(_) => write_literal(formatter, value),
            },
        }
    }
}

/// `LiteralImpl.toString()`: a STRING as `escapeStringLiteral` of it, a
/// LONG as `Long.toString`, any other type as
/// `cast(<escaped getValue(STRING)> as <type name, lower case>)`.
///
/// A literal is an in-memory single value without a stored binary, so its
/// STRING read cannot fail; should it all the same (froe's error, an array
/// literal Oak never builds), the joined value strings stand in.
fn write_literal(formatter: &mut Formatter<'_>, value: &PropertyValue) -> fmt::Result {
    let string = value
        .value_as(PropertyType::String, Origin::Memory, NO_STORE)
        .ok()
        .and_then(|read| text(&read, NO_STORE).ok())
        .or_else(|| internal_string(value, NO_STORE).ok())
        .unwrap_or_default();
    let string = string.lossy();
    match value.property_type {
        PropertyType::String => escape_string_literal(formatter, string),
        // `Long.toString(getValue(LONG))`: the STRING read of a LONG.
        PropertyType::Long => formatter.write_str(string),
        other => {
            formatter.write_str("cast(")?;
            escape_string_literal(formatter, string)?;
            write!(formatter, " as {})", lower_type_name(other))
        }
    }
}

/// `SQL2Parser.escapeStringLiteral`: `'…'`, every `'` doubled.
fn escape_string_literal(formatter: &mut Formatter<'_>, value: &str) -> fmt::Result {
    formatter.write_char('\'')?;
    for (index, part) in value.split('\'').enumerate() {
        if index > 0 {
            formatter.write_str("''")?;
        }
        formatter.write_str(part)?;
    }
    formatter.write_char('\'')
}

/// `ConstraintImpl` as a key of a Java hash collection (the type's docs):
///
/// * `AndImpl`/`OrImpl`: `List.hashCode()` of the children; equal only to
///   the same class with `List.equals` children;
/// * `InImpl`: `operand1.hashCode()`; equal only to an `InImpl` with an
///   equal `operand1` and an equal `HashSet` of `operand2`;
/// * every other: `toString().hashCode()`; equal to any constraint of the
///   same text — an `AndImpl` or `OrImpl` included, since `equals` runs on
///   the receiver's class (`self` is Java's receiver).
///
/// Not `Comparable`: tree-slot ties follow the identity-hash decision
/// (plan 0013 STATUS), with `java_hash`'s one order.
impl JavaHashed for Constraint {
    fn java_hash_code(&self) -> i32 {
        #[cfg(test)]
        work::tick();
        match self {
            Self::And(children) | Self::Or(children) => list_hash_code(children),
            Self::In { operand1, .. } => operand1.java_hash_code(),
            // `PropertyExistenceImpl`/`PropertyInexistenceImpl.hashCode()`:
            // `selectorName.hashCode() * 31 + pn.hashCode()`, `pn` the
            // property name as `normalizePropertyName` gives it (the name
            // itself before `init`); equality stays `toString` equality.
            Self::PropertyExistence {
                selector_name,
                property_name,
            }
            | Self::PropertyInexistence {
                selector_name,
                property_name,
            } => utf16_string_hash(selector_name)
                .wrapping_mul(31)
                .wrapping_add(utf16_string_hash(property_name)),
            _ => utf16_string_hash(&self.to_string()),
        }
    }

    fn java_equals(&self, other: &Self) -> bool {
        #[cfg(test)]
        work::tick();
        match (self, other) {
            (Self::And(mine), Self::And(theirs)) | (Self::Or(mine), Self::Or(theirs)) => {
                list_equals(mine, theirs)
            }
            (
                Self::In {
                    operand1: mine,
                    operand2: my_values,
                },
                Self::In {
                    operand1: theirs,
                    operand2: their_values,
                },
            ) => mine.java_equals(theirs) && hash_sets_equal(my_values, their_values),
            // `AndImpl`, `OrImpl` and `InImpl` equal only their own class.
            (Self::And(_) | Self::Or(_) | Self::In { .. }, _) => false,
            _ => self.to_string() == other.to_string(),
        }
    }
}

/// `List.hashCode()`: `31 * h + e.hashCode()` from 1.
fn list_hash_code(children: &[Constraint]) -> i32 {
    children.iter().fold(1i32, |hash, child| {
        hash.wrapping_mul(31).wrapping_add(child.java_hash_code())
    })
}

/// `List.equals`: the same length and `mine[i].equals(theirs[i])`.
fn list_equals(mine: &[Constraint], theirs: &[Constraint]) -> bool {
    mine.len() == theirs.len()
        && mine
            .iter()
            .zip(theirs)
            .all(|(mine, theirs)| mine.java_equals(theirs))
}

/// `new HashSet<>(mine).equals(new HashSet<>(theirs))`
/// (`AbstractSet.equals`): the same size, and the first set contains
/// every element of the second.
fn hash_sets_equal(mine: &[StaticOperand], theirs: &[StaticOperand]) -> bool {
    let mine = GenericJavaHashSet::copy_of_collection(mine.iter().cloned());
    let theirs = GenericJavaHashSet::copy_of_collection(theirs.iter().cloned());
    mine.len() == theirs.len() && theirs.iter().all(|value| mine.contains(value))
}

/// `DynamicOperandImpl` as a key: `toString().hashCode()`, equal when the
/// texts are. Not `Comparable` (the identity-hash decision applies).
impl JavaHashed for DynamicOperand {
    fn java_hash_code(&self) -> i32 {
        utf16_string_hash(&self.to_string())
    }

    fn java_equals(&self, other: &Self) -> bool {
        self.to_string() == other.to_string()
    }
}

#[cfg(test)]
mod tests;
