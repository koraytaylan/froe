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
//! does. So the texts are built as [`JavaText`] ([`JavaString`]), from the
//! model's Java-text names, paths and values, and the hashes below run over
//! their UTF-16 units (`String.hashCode`), as Java's do. `Display` is the
//! text with each lone surrogate as U+FFFD, for tests only.
//!
//! A [`FullTextExpression`](super::FullTextExpression) has no text here:
//! `FullTextSearchImpl` prints its static operand, not the parsed
//! expression, and the expression's own text is `text_form`
//! (`crate::query::language::fulltext`).

use std::fmt::{self, Display, Formatter};

use crate::query::model::values::compare::internal_string;
use crate::query::model::values::conversion::{NO_STORE, Origin, cast, text};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue};

use super::{
    Column, Constraint, DynamicOperand, Join, JoinCondition, JoinType, Operator, Ordering, Query,
    Selector, Source, Statement, StaticOperand, Union,
};

mod hash;

use hash::{
    StrongUtf16Hasher, constraint_work_units, operand_strong_hash, static_operand_work_units,
};

/// A tree node and its Oak `toString()`, as the Java string it is.
pub(crate) trait JavaString {
    /// Appends the text to `out`.
    fn write_java(&self, out: &mut JavaText);

    /// The text.
    fn java_text(&self) -> JavaText {
        let mut out = JavaText::new();
        self.write_java(&mut out);
        out
    }

    /// Strong 64-bit collision-resistant hash over the node's UTF-16 text.
    fn strong_hash(&self) -> u64 {
        let mut hasher = StrongUtf16Hasher::default();
        let text = self.java_text();
        hasher.push_text(&text);
        hasher.finish()
    }

    /// Estimated text-comparison work units without materialising `JavaText`.
    fn work_units(&self) -> usize {
        1
    }
}

/// `Display` for tests: the Java text, each lone surrogate as U+FFFD.
macro_rules! test_display {
    ($($node:ty),* $(,)?) => {
        $(
            #[cfg(test)]
            impl Display for $node {
                fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
                    formatter.write_str(self.java_text().lossy())
                }
            }
        )*
    };
}

test_display!(
    Query,
    Union,
    Statement,
    Column,
    Ordering,
    Source,
    Selector,
    Join,
    JoinCondition,
    Constraint,
    DynamicOperand,
    StaticOperand,
);

/// Output sink for Java AST text: either materialising a [`JavaText`] or
/// streaming its UTF-16 `String.hashCode()` without allocating.
pub(super) trait JavaTextSink {
    fn push(&mut self, character: char);
    fn push_str(&mut self, text: &str);
    fn push_text(&mut self, text: &JavaText);
    fn push_units(&mut self, units: &[u16]);
}

impl JavaTextSink for JavaText {
    fn push(&mut self, character: char) {
        Self::push(self, character);
    }

    fn push_str(&mut self, text: &str) {
        Self::push_str(self, text);
    }

    fn push_text(&mut self, text: &JavaText) {
        Self::push_text(self, text);
    }

    fn push_units(&mut self, units: &[u16]) {
        if !units.is_empty() {
            Self::push_text(self, &Self::from_units(units));
        }
    }
}

/// Internal streaming counterpart of [`JavaString`] for nodes that can be
/// hashed directly into [`Utf16Hasher`].
pub(super) trait JavaSink {
    fn write_sink(&self, out: &mut impl JavaTextSink);
}

/// `text` with every `from` replaced by `to`, appended to `out`: Java's
/// `replace`/`replaceAll` of an ASCII character, unit by unit.
fn push_replacing(out: &mut impl JavaTextSink, text: &JavaText, from: char, to: &str) {
    if let Some(text) = text.as_str() {
        for (index, part) in text.split(from).enumerate() {
            if index > 0 {
                out.push_str(to);
            }
            out.push_str(part);
        }
    } else {
        let from = u16::try_from(u32::from(from)).expect("an ASCII character");
        let units = text.units();
        let mut start = 0;
        for (index, &unit) in units.iter().enumerate() {
            if unit == from {
                out.push_units(&units[start..index]);
                out.push_str(to);
                start = index + 1;
            }
        }
        out.push_units(&units[start..]);
    }
}

/// `AstElement.quote`: `[name]`, every `]` doubled.
fn quote(out: &mut impl JavaTextSink, name: &JavaText) {
    out.push('[');
    push_replacing(out, name, ']', "]]");
    out.push(']');
}

/// [`quote`] of a name the model holds as Rust text (a selector or a
/// node type).
fn quote_str(out: &mut impl JavaTextSink, name: &str) {
    out.push('[');
    for (index, part) in name.split(']').enumerate() {
        if index > 0 {
            out.push_str("]]");
        }
        out.push_str(part);
    }
    out.push(']');
}

/// `[selector].[property]`.
fn quote_property(out: &mut impl JavaTextSink, selector: &str, property: &JavaText) {
    quote_str(out, selector);
    out.push('.');
    quote(out, property);
}

/// Whether `constraint.java_text().lossy().contains(' ')` holds, without
/// materialising intermediate [`JavaText`] buffers.
fn constraint_needs_parentheses(constraint: &Constraint) -> bool {
    let mut current = constraint;
    loop {
        match current {
            Constraint::And(children) | Constraint::Or(children) if children.len() == 1 => {
                current = &children[0];
            }
            Constraint::And(children) | Constraint::Or(children) => {
                return children.len() > 1;
            }
            Constraint::Not(_)
            | Constraint::Comparison { .. }
            | Constraint::In { .. }
            | Constraint::PropertyExistence { .. }
            | Constraint::PropertyInexistence { .. }
            | Constraint::FullTextSearch { .. }
            | Constraint::SameNode { .. }
            | Constraint::ChildNode { .. }
            | Constraint::DescendantNode { .. }
            | Constraint::Spellcheck { .. }
            | Constraint::Suggest { .. }
            | Constraint::Similar { .. }
            | Constraint::Native { .. } => return true,
        }
    }
}

/// `AstElement.protect`: the text, in parentheses if it holds a space.
fn protect(out: &mut impl JavaTextSink, constraint: &Constraint) {
    if constraint_needs_parentheses(constraint) {
        out.push('(');
        constraint.write_sink(out);
        out.push(')');
    } else {
        constraint.write_sink(out);
    }
}

/// `items` joined by `separator` into any [`JavaTextSink`].
fn join_sink<T: JavaSink>(out: &mut impl JavaTextSink, items: &[T], separator: &str) {
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        item.write_sink(out);
    }
}

/// `items` joined by `separator`.
fn join<T: JavaString>(out: &mut JavaText, items: &[T], separator: &str) {
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        item.write_java(out);
    }
}

/// The ` order by …` tail of `QueryImpl`/`UnionQueryImpl`; Oak's
/// `orderings` is `null` without `ORDER BY` (the parser reads at least
/// one), which the model writes as an empty list.
fn order_by(out: &mut JavaText, orderings: &[Ordering]) {
    if orderings.is_empty() {
        return;
    }
    out.push_str(" order by ");
    join(out, orderings, ", ");
}

/// `PropertyType.nameFromValue(t).toLowerCase(Locale.ENGLISH)` streamed
/// without allocating.
fn write_lower_type_name(out: &mut impl JavaTextSink, property_type: PropertyType) {
    for byte in property_type.jcr_name().bytes() {
        out.push(char::from(byte.to_ascii_lowercase()));
    }
}

/// `QueryImpl.toString()`.
impl JavaString for Query {
    fn write_java(&self, out: &mut JavaText) {
        out.push_str("select ");
        join(out, &self.columns, ", ");
        out.push_str(" from ");
        self.source.write_java(out);
        if let Some(constraint) = &self.constraint {
            out.push_str(" where ");
            constraint.write_java(out);
        }
        order_by(out, &self.orderings);
    }
}

/// `UnionQueryImpl.toString()`: `<left> union [all ]<right>[ order by …]`.
/// Each side prints the copy of the orderings it was given as well.
impl JavaString for Union {
    fn write_java(&self, out: &mut JavaText) {
        self.left.write_java(out);
        out.push_str(" union ");
        if self.all {
            out.push_str("all ");
        }
        self.right.write_java(out);
        order_by(out, &self.orderings);
    }
}

/// The query's or the union's text.
impl JavaString for Statement {
    fn write_java(&self, out: &mut JavaText) {
        match self {
            Self::Query(query) => query.write_java(out),
            Self::Union(union) => union.write_java(out),
        }
    }
}

/// `ColumnImpl.toString()` (`FacetColumnImpl` inherits it):
/// `[sel].[prop] as [col]`.
impl JavaString for Column {
    fn write_java(&self, out: &mut JavaText) {
        quote_property(out, &self.selector_name, &self.property_name);
        out.push_str(" as ");
        quote(out, &self.column_name);
    }
}

/// `OrderingImpl.toString()`: `operand + " " + order.name()`, the enum
/// constant's name (`ASCENDING`, `DESCENDING`), not its `asc`/`desc`.
impl JavaString for Ordering {
    fn write_java(&self, out: &mut JavaText) {
        self.operand.write_java(out);
        out.push_str(if self.descending {
            " DESCENDING"
        } else {
            " ASCENDING"
        });
    }
}

/// `SelectorImpl`'s or `JoinImpl`'s text.
impl JavaString for Source {
    fn write_java(&self, out: &mut JavaText) {
        match self {
            Self::Selector(selector) => selector.write_java(out),
            Self::Join(join) => join.write_java(out),
        }
    }
}

/// `SelectorImpl.toString()`: `[nodeTypeName] as [sel]`, the type node's
/// `jcr:nodeTypeName` (`NodeTypeInfo.getNodeTypeName()`), not the name as
/// written.
/// A `null` name (task 1375's F7b) is `quote(null)`'s
/// `NullPointerException` in Oak, which `Display` cannot raise; it prints
/// `null` instead. Oak reads this text only for a union's statement and
/// plan, after `getPlan()`, whose selector text fails first
/// (`engine::selection::explain`), so the stand-in is never shown.
impl JavaString for Selector {
    fn write_java(&self, out: &mut JavaText) {
        match &self.node_type_name {
            Some(name) => quote_str(out, name),
            None => out.push_str("null"),
        }
        out.push_str(" as ");
        quote_str(out, &self.selector_name);
    }
}

/// `JoinImpl.toString()`: `<left> <joinType> <right> on <condition>`.
impl JavaString for Join {
    fn write_java(&self, out: &mut JavaText) {
        self.left.write_java(out);
        out.push(' ');
        out.push_str(&self.join_type.to_string());
        out.push(' ');
        self.right.write_java(out);
        out.push_str(" on ");
        self.condition.write_java(out);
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
impl JavaString for JoinCondition {
    fn write_java(&self, out: &mut JavaText) {
        match self {
            Self::Equi {
                selector1,
                property1,
                selector2,
                property2,
            } => {
                quote_str(out, selector1);
                out.push('.');
                quote_str(out, property1);
                out.push_str(" = ");
                quote_str(out, selector2);
                out.push('.');
                quote_str(out, property2);
            }
            // `selector2Path` is printed when non-null; the parser always
            // supplies one (`.` by default).
            Self::SameNode {
                selector1,
                selector2,
                selector2_path,
            } => {
                out.push_str("issamenode(");
                quote_str(out, selector1);
                out.push_str(", ");
                quote_str(out, selector2);
                out.push_str(", ");
                quote_str(out, selector2_path);
                out.push(')');
            }
            Self::ChildNode { child, parent } => {
                selector_pair(out, "ischildnode(", child, parent);
            }
            Self::DescendantNode {
                descendant,
                ancestor,
            } => selector_pair(out, "isdescendantnode(", descendant, ancestor),
        }
    }
}

/// `<function>([first], [second])`.
fn selector_pair(out: &mut impl JavaTextSink, function: &str, first: &str, second: &str) {
    out.push_str(function);
    quote_str(out, first);
    out.push_str(", ");
    quote_str(out, second);
    out.push(')');
}

/// `<function>([selector], [path])`.
fn selector_and_path(out: &mut impl JavaTextSink, function: &str, selector: &str, path: &JavaText) {
    out.push_str(function);
    quote_str(out, selector);
    out.push_str(", ");
    quote(out, path);
    out.push(')');
}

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

/// The `toString()` of the `ConstraintImpl` subclasses.
impl JavaString for Constraint {
    fn write_java(&self, out: &mut JavaText) {
        self.write_sink(out);
    }

    fn work_units(&self) -> usize {
        constraint_work_units(self)
    }
}

impl JavaSink for Constraint {
    fn write_sink(&self, out: &mut impl JavaTextSink) {
        #[cfg(test)]
        work::tick();
        match self {
            // `AndImpl` prints a lone child unprotected; `OrImpl` has no
            // such case.
            Self::And(children) if children.len() == 1 => children[0].write_sink(out),
            Self::And(children) => protected_list(out, children, " and "),
            Self::Or(children) => protected_list(out, children, " or "),
            Self::Not(child) => {
                out.push_str("not ");
                protect(out, child);
            }
            Self::Comparison {
                operand1,
                operator,
                operand2,
            } => {
                operand1.write_sink(out);
                out.push(' ');
                out.push_str(operator.as_str());
                out.push(' ');
                operand2.write_sink(out);
            }
            Self::In { operand1, operand2 } => {
                operand1.write_sink(out);
                out.push_str(" in(");
                join_sink(out, operand2, ", ");
                out.push(')');
            }
            Self::PropertyExistence {
                selector_name,
                property_name,
            } => {
                quote_property(out, selector_name, property_name);
                out.push_str(" is not null");
            }
            Self::PropertyInexistence {
                selector_name,
                property_name,
            } => {
                quote_property(out, selector_name, property_name);
                out.push_str(" is null");
            }
            Self::FullTextSearch {
                selector_name,
                relative_path,
                property_name,
                expression,
                negated,
            } => write_full_text_search(
                out,
                selector_name,
                relative_path.as_ref(),
                property_name.as_ref(),
                expression,
                *negated,
            ),
            Self::SameNode {
                selector_name,
                path,
            } => selector_and_path(out, "issamenode(", selector_name, path),
            Self::ChildNode {
                selector_name,
                path,
            } => selector_and_path(out, "ischildnode(", selector_name, path),
            Self::DescendantNode {
                selector_name,
                path,
            } => selector_and_path(out, "isdescendantnode(", selector_name, path),
            Self::Spellcheck {
                selector_name,
                expression,
            } => selector_and_operand(out, "spellcheck(", selector_name, expression),
            Self::Suggest {
                selector_name,
                expression,
            } => selector_and_operand(out, "suggest(", selector_name, expression),
            // The property name follows the quoted selector unquoted.
            Self::Similar {
                selector_name,
                property_name,
                path_expression,
            } => write_similar(out, selector_name, property_name.as_ref(), path_expression),
            Self::Native {
                selector_name,
                language,
                expression,
            } => {
                out.push_str("native(");
                quote_str(out, selector_name);
                out.push_str(", ");
                quote_str(out, language);
                out.push_str(", ");
                expression.write_sink(out);
                out.push(')');
            }
        }
    }
}

/// `FullTextSearchImpl.toString()` / `NotFullTextSearchImpl.toString()`.
fn write_full_text_search(
    out: &mut impl JavaTextSink,
    selector_name: &str,
    relative_path: Option<&JavaText>,
    property_name: Option<&JavaText>,
    expression: &StaticOperand,
    negated: bool,
) {
    // `NotFullTextSearchImpl`: `"not " + super.toString()`.
    if negated {
        out.push_str("not ");
    }
    out.push_str("contains(");
    quote_str(out, selector_name);
    out.push('.');
    match relative_path {
        Some(path) => {
            out.push('[');
            push_replacing(out, path, ']', "]]");
            out.push('/');
            match property_name {
                Some(name) => push_replacing(out, name, ']', "]]"),
                None => out.push('*'),
            }
            out.push(']');
        }
        None => match property_name {
            Some(name) => quote(out, name),
            None => quote_str(out, "*"),
        },
    }
    out.push_str(", ");
    expression.write_sink(out);
    out.push(')');
}

/// `SimilarImpl.toString()`.
fn write_similar(
    out: &mut impl JavaTextSink,
    selector_name: &str,
    property_name: Option<&JavaText>,
    path_expression: &StaticOperand,
) {
    out.push_str("similar(");
    quote_str(out, selector_name);
    if let Some(property) = property_name {
        out.push('.');
        out.push_text(property);
    }
    out.push_str(", ");
    path_expression.write_sink(out);
    out.push(')');
}

/// The children, each `protect`ed, joined by `separator`.
fn protected_list(out: &mut impl JavaTextSink, children: &[Constraint], separator: &str) {
    for (index, child) in children.iter().enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        protect(out, child);
    }
}

/// `<function>([sel], <operand>)`.
fn selector_and_operand(
    out: &mut impl JavaTextSink,
    function: &str,
    selector: &str,
    operand: &StaticOperand,
) {
    out.push_str(function);
    quote_str(out, selector);
    out.push_str(", ");
    operand.write_sink(out);
    out.push(')');
}

impl Operator {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::GreaterThan => ">",
            Self::GreaterOrEqual => ">=",
            Self::LessThan => "<",
            Self::LessOrEqual => "<=",
            Self::Like => "like",
        }
    }
}

/// `Operator.toString()`: its `name`.
impl Display for Operator {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The `toString()` of the `DynamicOperandImpl` subclasses.
impl JavaString for DynamicOperand {
    fn work_units(&self) -> usize {
        hash::dynamic_operand_work_units(self)
    }

    fn write_java(&self, out: &mut JavaText) {
        self.write_sink(out);
    }
}

impl JavaSink for DynamicOperand {
    fn write_sink(&self, out: &mut impl JavaTextSink) {
        match self {
            Self::PropertyValue {
                selector_name,
                property_name,
                property_type,
            } => match property_type {
                // `UNDEFINED` prints the plain property.
                None => quote_property(out, selector_name, property_name),
                Some(property_type) => {
                    out.push_str("property(");
                    quote_property(out, selector_name, property_name);
                    out.push_str(", '");
                    write_lower_type_name(out, *property_type);
                    out.push_str("')");
                }
            },
            Self::Length(operand) => wrapped_operand(out, "length(", operand),
            Self::NodeName(selector) => selector_function(out, "name(", selector),
            Self::NodeLocalName(selector) => selector_function(out, "localname(", selector),
            Self::Path(selector) => selector_function(out, "path(", selector),
            Self::Score(selector) => selector_function(out, "score(", selector),
            Self::LowerCase(operand) => wrapped_operand(out, "lower(", operand),
            Self::UpperCase(operand) => wrapped_operand(out, "upper(", operand),
            Self::Coalesce(first, second) => {
                out.push_str("coalesce(");
                first.write_sink(out);
                out.push_str(", ");
                second.write_sink(out);
                out.push(')');
            }
            Self::First(operand) => wrapped_operand(out, "first(", operand),
        }
    }
}

/// `<function>(<operand>)`.
fn wrapped_operand(out: &mut impl JavaTextSink, function: &str, operand: &DynamicOperand) {
    out.push_str(function);
    operand.write_sink(out);
    out.push(')');
}

/// `<function>([sel])`.
fn selector_function(out: &mut impl JavaTextSink, function: &str, selector: &str) {
    out.push_str(function);
    quote_str(out, selector);
    out.push(')');
}

/// The `toString()` of the `StaticOperandImpl` subclasses.
///
/// A pending [`StaticOperand::Cast`] prints as the literal its conversion
/// gives, which is what Oak's parser holds (it converts at once). One that
/// cannot convert never reaches a text in Oak (the parser throws); froe
/// prints its operand, as its hash does ([`StaticOperand`]'s `JavaHashed`).
impl JavaString for StaticOperand {
    fn write_java(&self, out: &mut JavaText) {
        self.write_sink(out);
    }

    fn strong_hash(&self) -> u64 {
        operand_strong_hash(self)
    }

    fn work_units(&self) -> usize {
        static_operand_work_units(self)
    }
}

impl JavaSink for StaticOperand {
    fn write_sink(&self, out: &mut impl JavaTextSink) {
        match self {
            Self::Literal(value) => write_literal(out, value),
            Self::BindVariable(name) => {
                out.push('$');
                out.push_str(name);
            }
            Self::Cast { value, target } => match cast(value, *target) {
                Ok(converted) => write_literal(out, &converted),
                Err(_) => write_literal(out, value),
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
fn write_literal(out: &mut impl JavaTextSink, value: &PropertyValue) {
    let string = value
        .value_as(PropertyType::String, Origin::Memory, NO_STORE)
        .ok()
        .and_then(|read| text(&read, NO_STORE).ok())
        .or_else(|| internal_string(value, NO_STORE).ok())
        .unwrap_or_default();
    match value.property_type {
        PropertyType::String => escape_string_literal(out, &string),
        // `Long.toString(getValue(LONG))`: the STRING read of a LONG.
        PropertyType::Long => out.push_text(&string),
        other => {
            out.push_str("cast(");
            escape_string_literal(out, &string);
            out.push_str(" as ");
            write_lower_type_name(out, other);
            out.push(')');
        }
    }
}

/// `SQL2Parser.escapeStringLiteral`: `'…'`, every `'` doubled.
fn escape_string_literal(out: &mut impl JavaTextSink, value: &JavaText) {
    out.push('\'');
    push_replacing(out, value, '\'', "''");
    out.push('\'');
}

#[cfg(test)]
mod tests;
