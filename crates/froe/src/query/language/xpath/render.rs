//! The converter's statement model (`Statement`, `Selector`,
//! `Expression`, `Order`) and its one-line SQL-2 rendering (QL §7.4–§7.6,
//! §7.9).
//!
//! Oak's model is a graph of mutable Java objects: a property refers to its
//! `Selector` and renders with that selector's name and `onlySelector` flag,
//! and an `InCondition`'s list is shared with the condition it was merged
//! from. Selectors live here in an arena ([`Selectors`], indexed by
//! [`SelectorId`]); expressions are reference-counted ([`Expr`]) so that
//! `optimize`'s identity checks (`l != left`) and the shared `in` list keep
//! Java's semantics. Text is Java text: UTF-16 units, since an ISO 9075
//! escape can decode to an unpaired surrogate.

use std::cell::RefCell;
use std::rc::Rc;

use crate::query::model::settings::Settings;

use super::iso9075;
use super::tokenizer::{java_trim, message_text, units};
use crate::java::unicode::character;
use crate::query::QueryError;
use crate::query::model::ast::QueryOptions;
use crate::query::model::ast::Traversal;

pub(super) use super::tokenizer::ILLEGAL_ARGUMENT_EXCEPTION;

/// `Expression.PRECEDENCE_OR`.
pub(super) const PRECEDENCE_OR: u8 = 1;
/// `Expression.PRECEDENCE_AND`.
pub(super) const PRECEDENCE_AND: u8 = 2;
/// `Expression.PRECEDENCE_CONDITION`.
pub(super) const PRECEDENCE_CONDITION: u8 = 3;
/// `Expression.PRECEDENCE_OPERAND`.
const PRECEDENCE_OPERAND: u8 = 4;

/// A selector's place in [`Selectors`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SelectorId(pub(super) usize);

/// `Selector`.
#[derive(Clone, Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    clippy::struct_field_names,
    reason = "mirrors Oak's Selector field for field"
)]
pub(super) struct Selector {
    /// `name`: `a`, `b`, … (one unit).
    pub(super) name: u16,
    /// `onlySelector`.
    pub(super) only_selector: bool,
    /// `nodeType` (the raw token, not decoded).
    pub(super) node_type: Option<Vec<u16>>,
    /// `isChild`.
    pub(super) is_child: bool,
    /// `isParent`.
    pub(super) is_parent: bool,
    /// `isDescendant`.
    pub(super) is_descendant: bool,
    /// `path` (first selector only).
    pub(super) path: Vec<u16>,
    /// `nodeName`.
    pub(super) node_name: Option<Vec<u16>>,
    /// `condition`.
    pub(super) condition: Option<Expr>,
    /// `joinCondition`.
    pub(super) join_condition: Option<Expr>,
}

/// Every `Selector` object a conversion (with its union parts) created,
/// and how many union parts it has converted.
#[derive(Debug, Default)]
pub(super) struct Selectors(Vec<Selector>, pub(super) usize);

impl Selectors {
    /// `new Selector()` (or `new Selector(s)` given a copy).
    pub(super) fn add(&mut self, selector: Selector) -> SelectorId {
        self.0.push(selector);
        SelectorId(self.0.len() - 1)
    }

    /// The selector `id`.
    pub(super) fn get(&self, id: SelectorId) -> &Selector {
        &self.0[id.0]
    }

    /// The selector `id`, to change.
    pub(super) fn get_mut(&mut self, id: SelectorId) -> &mut Selector {
        &mut self.0[id.0]
    }
}

/// A shared `Expression`.
pub(super) type Expr = Rc<Expression>;

/// An `Expression` and the depth of its tree (the nesting bound).
#[derive(Debug)]
pub(super) struct Expression {
    /// What it is.
    pub(super) kind: Kind,
    /// 1 for a leaf, else one more than its deepest child.
    pub(super) depth: usize,
}

/// The `Expression` subclasses.
#[derive(Debug)]
pub(super) enum Kind {
    /// `Literal`: the SQL-2 text and the raw text.
    Literal {
        /// `value`.
        value: Vec<u16>,
        /// `rawText`.
        raw: Vec<u16>,
    },
    /// `Condition`, `OrCondition` (operator `or`) and `AndCondition`
    /// (operator `and`).
    Condition {
        /// `left`.
        left: Option<Expr>,
        /// `operator`.
        operator: &'static str,
        /// `right`.
        right: Option<Expr>,
        /// `precedence`.
        precedence: u8,
    },
    /// `InCondition`; the list is shared as Oak shares it.
    In {
        /// `left`.
        left: Expr,
        /// `list`.
        list: Rc<RefCell<Vec<Expr>>>,
    },
    /// `Contains`.
    Contains {
        /// `left`.
        left: Expr,
        /// `right`.
        right: Expr,
    },
    /// `NativeFunction`.
    Native {
        /// The selector name (one unit).
        selector: u16,
        /// `language`.
        language: Expr,
        /// `expression`.
        expression: Expr,
    },
    /// `Similar`.
    Similar {
        /// `property`.
        property: Expr,
        /// `path`.
        path: Expr,
    },
    /// `Spellcheck`.
    Spellcheck(Expr),
    /// `Suggest`.
    Suggest(Expr),
    /// `Function`.
    Function {
        /// `name`.
        name: &'static str,
        /// `params`.
        params: Vec<Expr>,
    },
    /// `Cast`.
    Cast {
        /// `expr`.
        expr: Expr,
        /// `type`.
        to: &'static str,
    },
    /// `SelectorExpr`.
    SelectorExpr(SelectorId),
    /// `Property`.
    Property {
        /// `selector`.
        selector: SelectorId,
        /// `name`.
        name: Vec<u16>,
        /// `thereWasNoAt`.
        there_was_no_at: bool,
    },
}

impl Expression {
    /// A new expression; its depth follows from its children.
    pub(super) fn new(kind: Kind) -> Expr {
        let children: Vec<&Expr> = match &kind {
            Kind::Literal { .. } | Kind::SelectorExpr(_) | Kind::Property { .. } => Vec::new(),
            Kind::Condition { left, right, .. } => left.iter().chain(right.iter()).collect(),
            Kind::In { left, .. } => vec![left],
            Kind::Contains { left, right } => vec![left, right],
            Kind::Native {
                language,
                expression,
                ..
            } => vec![language, expression],
            Kind::Similar { property, path } => vec![property, path],
            Kind::Spellcheck(term) | Kind::Suggest(term) => vec![term],
            Kind::Function { params, .. } => params.iter().collect(),
            Kind::Cast { expr, .. } => vec![expr],
        };
        let mut depth = 1 + children.iter().map(|child| child.depth).max().unwrap_or(0);
        if let Kind::In { list, .. } = &kind {
            depth = depth.max(
                1 + list
                    .borrow()
                    .iter()
                    .map(|item| item.depth)
                    .max()
                    .unwrap_or(0),
            );
        }
        Rc::new(Self { kind, depth })
    }

    /// `Literal.newString(s)`: the escaped SQL-2 string.
    pub(super) fn string(raw: Vec<u16>) -> Expr {
        Self::new(Kind::Literal {
            value: escape_string_literal(&raw),
            raw,
        })
    }

    /// `Literal.newNumber(s)`.
    pub(super) fn number(raw: Vec<u16>) -> Expr {
        Self::new(Kind::Literal {
            value: raw.clone(),
            raw,
        })
    }

    /// `Literal.newBoolean(b)`.
    pub(super) fn boolean(value: bool) -> Expr {
        let text = units(if value { "true" } else { "false" });
        Self::new(Kind::Literal {
            value: text.clone(),
            raw: text,
        })
    }

    /// `Literal.newBindVariable(s)`: the text `@s`, the raw text `s`.
    pub(super) fn bind_variable(name: Vec<u16>) -> Expr {
        let mut value = units("@");
        value.extend_from_slice(&name);
        Self::new(Kind::Literal { value, raw: name })
    }

    /// A `Condition` of `precedence` 3.
    pub(super) fn condition(left: Expr, operator: &'static str, right: Option<Expr>) -> Expr {
        Self::new(Kind::Condition {
            left: Some(left),
            operator,
            right,
            precedence: PRECEDENCE_CONDITION,
        })
    }

    /// `OrCondition`.
    pub(super) fn or(left: Expr, right: Expr) -> Expr {
        Self::new(Kind::Condition {
            left: Some(left),
            operator: "or",
            right: Some(right),
            precedence: PRECEDENCE_OR,
        })
    }

    /// `AndCondition`.
    pub(super) fn and(left: Expr, right: Expr) -> Expr {
        Self::new(Kind::Condition {
            left: Some(left),
            operator: "and",
            right: Some(right),
            precedence: PRECEDENCE_AND,
        })
    }

    /// `Expression.and(old, add)`: either side may be absent.
    pub(super) fn and_optional(old: Option<Expr>, add: Option<Expr>) -> Option<Expr> {
        match (old, add) {
            (None, add) => add,
            (old, None) => old,
            (Some(old), Some(add)) => Some(Self::and(old, add)),
        }
    }

    /// `Function(name)` with `params`.
    pub(super) fn function(name: &'static str, params: Vec<Expr>) -> Expr {
        Self::new(Kind::Function { name, params })
    }

    /// `Property(selector, name, thereWasNoAt)`.
    pub(super) fn property(selector: SelectorId, name: Vec<u16>, there_was_no_at: bool) -> Expr {
        Self::new(Kind::Property {
            selector,
            name,
            there_was_no_at,
        })
    }

    /// The operator of a `Condition` (including `or` and `and`).
    pub(super) fn operator(&self) -> Option<&'static str> {
        match &self.kind {
            Kind::Condition { operator, .. } => Some(operator),
            _ => None,
        }
    }

    /// `isCondition()`.
    pub(super) fn is_condition(&self) -> bool {
        match &self.kind {
            Kind::Condition { .. }
            | Kind::In { .. }
            | Kind::Contains { .. }
            | Kind::Native { .. }
            | Kind::Similar { .. }
            | Kind::Spellcheck(_)
            | Kind::Suggest(_) => true,
            Kind::Function { name, .. } => *name == "contains" || *name == "not",
            _ => false,
        }
    }

    /// `getPrecedence()`.
    fn precedence(&self) -> u8 {
        match &self.kind {
            Kind::Condition { precedence, .. } => *precedence,
            _ => PRECEDENCE_OPERAND,
        }
    }

    /// `isName()`: the result is a name, subject to ISO 9075 escaping.
    pub(super) fn is_name(&self) -> bool {
        match &self.kind {
            Kind::Contains { left, .. } => left.is_name(),
            Kind::Function { name, params } => {
                if *name == "upper" || *name == "lower" {
                    params.first().is_some_and(|param| param.is_name())
                } else {
                    *name == "name"
                }
            }
            _ => false,
        }
    }

    /// `getColumnAliasName()`: a property's name, else the text.
    pub(super) fn column_alias_name(&self, selectors: &Selectors) -> Result<Vec<u16>, QueryError> {
        match &self.kind {
            Kind::Property { name, .. } => Ok(name.clone()),
            _ => self.text(selectors),
        }
    }

    /// `getLeft()`.
    pub(super) fn left(&self) -> Option<&Expr> {
        match &self.kind {
            Kind::Condition { left, .. } => left.as_ref(),
            Kind::In { left, .. } => Some(left),
            _ => None,
        }
    }

    /// `getRight()`: a condition's right side as a one-element list, an
    /// `in` condition's list.
    pub(super) fn right_list(&self) -> Option<Vec<Option<Expr>>> {
        match &self.kind {
            Kind::Condition { right, .. } => Some(vec![right.clone()]),
            Kind::In { list, .. } => Some(list.borrow().iter().cloned().map(Some).collect()),
            _ => None,
        }
    }

    /// `getCommonLeftPart()`: the left side's text of an `=` condition or
    /// an `in` condition; for `or`, the part both sides share.
    pub(super) fn common_left_part(
        &self,
        selectors: &Selectors,
    ) -> Result<Option<Vec<u16>>, QueryError> {
        match &self.kind {
            Kind::Condition {
                left: Some(left),
                operator: "=",
                ..
            }
            | Kind::In { left, .. } => Ok(Some(left.text(selectors)?)),
            Kind::Condition {
                left: Some(left),
                operator: "or",
                right: Some(right),
                ..
            } => {
                let l = left.common_left_part(selectors)?;
                let r = right.common_left_part(selectors)?;
                Ok(match (l, r) {
                    (Some(l), Some(r)) if l == r => Some(l),
                    _ => None,
                })
            }
            _ => Ok(None),
        }
    }

    /// `toString()`: the expression as SQL-2 text. A name compared with
    /// anything but a literal throws `IllegalArgumentException`, as Oak's
    /// `Condition.toString` does.
    pub(super) fn text(&self, selectors: &Selectors) -> Result<Vec<u16>, QueryError> {
        let mut out = Vec::new();
        match &self.kind {
            Kind::Literal { value, .. } => out.extend_from_slice(value),
            Kind::Condition {
                left,
                operator,
                right,
                precedence,
            } => {
                return condition_text(
                    left.as_ref(),
                    operator,
                    right.as_ref(),
                    *precedence,
                    selectors,
                );
            }
            Kind::In { left, list } => {
                out.extend(left.text(selectors)?);
                out.extend(units(" in("));
                for (index, item) in list.borrow().iter().enumerate() {
                    if index > 0 {
                        out.extend(units(", "));
                    }
                    out.extend(item.text(selectors)?);
                }
                out.push(u16::from(b')'));
            }
            Kind::Contains { left, right } => {
                out.extend(units("contains("));
                match &left.kind {
                    Kind::Property {
                        selector,
                        name,
                        there_was_no_at: true,
                    } => {
                        let mut name = name.clone();
                        name.extend(units("/*"));
                        out.extend(property_text(selectors.get(*selector), &name));
                    }
                    _ => out.extend(left.text(selectors)?),
                }
                out.extend(units(", "));
                out.extend(right.text(selectors)?);
                out.push(u16::from(b')'));
            }
            Kind::Native {
                selector,
                language,
                expression,
            } => {
                out.extend(units("native("));
                out.push(*selector);
                out.extend(units(", "));
                out.extend(language.text(selectors)?);
                out.extend(units(", "));
                out.extend(expression.text(selectors)?);
                out.push(u16::from(b')'));
            }
            Kind::Similar { property, path } => {
                out.extend(units("similar("));
                out.extend(property.text(selectors)?);
                out.extend(units(", "));
                out.extend(path.text(selectors)?);
                out.push(u16::from(b')'));
            }
            Kind::Spellcheck(term) | Kind::Suggest(term) => {
                out.extend(units(if matches!(self.kind, Kind::Spellcheck(_)) {
                    "spellcheck("
                } else {
                    "suggest("
                }));
                out.extend(term.text(selectors)?);
                out.push(u16::from(b')'));
            }
            Kind::Function { name, params } => {
                out.extend(units(name));
                out.push(u16::from(b'('));
                for (index, param) in params.iter().enumerate() {
                    if index > 0 {
                        out.extend(units(", "));
                    }
                    out.extend(param.text(selectors)?);
                }
                out.push(u16::from(b')'));
            }
            Kind::Cast { expr, to } => {
                out.extend(units("cast("));
                out.extend(expr.text(selectors)?);
                out.extend(units(" as "));
                out.extend(units(to));
                out.push(u16::from(b')'));
            }
            Kind::SelectorExpr(id) => out.push(selectors.get(*id).name),
            Kind::Property { selector, name, .. } => {
                out.extend(property_text(selectors.get(*selector), name));
            }
        }
        Ok(out)
    }
}

/// `Property.toString()`: `[name]`, or `*`, prefixed by `sel.` unless the
/// selector is the only one.
fn property_text(selector: &Selector, name: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(name.len() + 4);
    if !selector.only_selector {
        out.push(selector.name);
        out.push(u16::from(b'.'));
    }
    if name == [u16::from(b'*')] {
        out.push(u16::from(b'*'));
    } else {
        out.push(u16::from(b'['));
        out.extend_from_slice(name);
        out.push(u16::from(b']'));
    }
    out
}

/// `Condition.toString()`.
fn condition_text(
    left: Option<&Expr>,
    operator: &str,
    right: Option<&Expr>,
    precedence: u8,
    selectors: &Selectors,
) -> Result<Vec<u16>, QueryError> {
    let (left_text, left_is_name) = match left {
        None => (Vec::new(), false),
        Some(left) => {
            let is_name = left.is_name();
            let mut text = left.text(selectors)?;
            if left.precedence() < precedence {
                text = parenthesised(text);
            }
            (text, is_name)
        }
    };
    let mut impossible = false;
    let right_text = match right {
        None => Vec::new(),
        Some(right) => {
            let mut text = if left_is_name && operator != "like" {
                let Kind::Literal { raw, .. } = &right.kind else {
                    let shown = right.text(selectors)?;
                    return Err(QueryError::new(
                        ILLEGAL_ARGUMENT_EXCEPTION,
                        format!(
                            "Can only compare a name against a string literal, not {}",
                            message_text(&shown)
                        ),
                    ));
                };
                let decoded = iso9075::decode(raw);
                let encoded = iso9075::encode(&decoded);
                if !equals_ignore_case(&encoded, raw) {
                    impossible = true;
                }
                escape_string_literal(&decoded)
            } else {
                right.text(selectors)?
            };
            if right.precedence() < precedence {
                text = parenthesised(right.text(selectors)?);
            }
            text
        }
    };
    if impossible {
        let mut out = units("upper(");
        out.extend(left_text);
        out.extend(units(") = 'never matches'"));
        return Ok(out);
    }
    let mut out = left_text;
    out.push(u16::from(b' '));
    out.extend(units(operator));
    out.push(u16::from(b' '));
    out.extend(right_text);
    Ok(java_trim(&out).to_vec())
}

/// `"(" + text + ")"`.
fn parenthesised(text: Vec<u16>) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len() + 2);
    out.push(u16::from(b'('));
    out.extend(text);
    out.push(u16::from(b')'));
    out
}

/// `String.equalsIgnoreCase`, unit by unit: equal, or equal upper-cased,
/// or equal lower-cased after upper-casing.
fn equals_ignore_case(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(&x, &y)| {
            if x == y {
                return true;
            }
            let (ux, uy) = (
                character::to_upper_case(u32::from(x)),
                character::to_upper_case(u32::from(y)),
            );
            ux == uy || character::to_lower_case(ux) == character::to_lower_case(uy)
        })
}

/// `SQL2Parser.escapeStringLiteral`: quoted, `'` doubled.
pub(super) fn escape_string_literal(value: &[u16]) -> Vec<u16> {
    let quote = u16::from(b'\'');
    let mut out = Vec::with_capacity(value.len() + 2);
    out.push(quote);
    for &unit in value {
        out.push(unit);
        if unit == quote {
            out.push(quote);
        }
    }
    out.push(quote);
    out
}

/// `Order`.
#[derive(Clone, Debug)]
pub(super) struct Order {
    /// `expr`.
    pub(super) expr: Expr,
    /// `descending`.
    pub(super) descending: bool,
}

impl Order {
    /// `Order.toString()`.
    fn text(&self, selectors: &Selectors) -> Result<Vec<u16>, QueryError> {
        let mut out = self.expr.text(selectors)?;
        if self.descending {
            out.extend(units(" desc"));
        }
        Ok(out)
    }
}

/// `Statement` or `UnionStatement`, by their fields.
#[derive(Clone, Debug, Default)]
pub(super) struct Statement {
    /// `explain`.
    pub(super) explain: bool,
    /// `measure`.
    pub(super) measure: bool,
    /// `orderList`.
    pub(super) order_list: Vec<Order>,
    /// `xpathQuery`: the comment's text, if any.
    pub(super) xpath_query: Option<Vec<u16>>,
    /// `queryOptions`: present only when the `XPath` had `option(…)`.
    pub(super) query_options: Option<QueryOptions>,
    /// What kind of statement.
    pub(super) body: Body,
}

/// A plain statement's own fields, or a union's two sides.
#[derive(Clone, Debug)]
pub(super) enum Body {
    /// `Statement`.
    Select {
        /// `columnSelector`.
        column_selector: SelectorId,
        /// `columnList`.
        column_list: Vec<Expr>,
        /// `selectors`.
        selectors: Vec<SelectorId>,
        /// `where`.
        where_clause: Option<Expr>,
    },
    /// `UnionStatement(s1, s2)`.
    Union(Box<Statement>, Box<Statement>),
}

impl Default for Body {
    fn default() -> Self {
        Self::Select {
            column_selector: SelectorId(0),
            column_list: Vec::new(),
            selectors: Vec::new(),
            where_clause: None,
        }
    }
}

impl Statement {
    /// `Statement.toString()` / `UnionStatement.toString()`.
    pub(super) fn text(&self, arena: &Selectors) -> Result<Vec<u16>, QueryError> {
        let mut out = Vec::new();
        if self.explain {
            out.extend(units("explain "));
        }
        if self.measure {
            out.extend(units("measure "));
        }
        match &self.body {
            Body::Union(s1, s2) => {
                out.extend(s1.text(arena)?);
                out.extend(units(" union "));
                out.extend(s2.text(arena)?);
            }
            Body::Select {
                column_selector,
                column_list,
                selectors,
                where_clause,
            } => {
                let column = arena.get(*column_selector);
                let several = selectors.len() > 1;
                out.extend(units("select "));
                out.extend(property_text(column, &units("jcr:path")));
                if several {
                    out.extend(units(" as [jcr:path]"));
                }
                out.extend(units(", "));
                out.extend(property_text(column, &units("jcr:score")));
                if several {
                    out.extend(units(" as [jcr:score]"));
                }
                if column_list.is_empty() {
                    out.extend(units(", "));
                    out.extend(property_text(column, &units("*")));
                } else {
                    for expr in column_list {
                        out.extend(units(", "));
                        out.extend(expr.text(arena)?);
                        if several {
                            out.extend(units(" as ["));
                            out.extend(expr.column_alias_name(arena)?);
                            out.push(u16::from(b']'));
                        }
                    }
                }
                out.extend(units(" from "));
                for (index, id) in selectors.iter().enumerate() {
                    let selector = arena.get(*id);
                    if index > 0 {
                        out.extend(units(" inner join "));
                    }
                    out.push(u16::from(b'['));
                    match &selector.node_type {
                        Some(node_type) => out.extend_from_slice(node_type),
                        None => out.extend(units("nt:base")),
                    }
                    out.extend(units("] as "));
                    out.push(selector.name);
                    if let Some(join) = &selector.join_condition {
                        out.extend(units(" on "));
                        out.extend(join.text(arena)?);
                    }
                }
                if let Some(where_clause) = where_clause {
                    out.extend(units(" where "));
                    out.extend(where_clause.text(arena)?);
                }
            }
        }
        if !self.order_list.is_empty() {
            out.extend(units(" order by "));
            for (index, order) in self.order_list.iter().enumerate() {
                if index > 0 {
                    out.extend(units(", "));
                }
                out.extend(order.text(arena)?);
            }
        }
        if let Some(options) = &self.query_options {
            append_query_options(&mut out, options);
        }
        if let Some(xpath) = &self.xpath_query {
            append_xpath_as_comment(&mut out, xpath);
        }
        Ok(out)
    }
}

/// `Statement.appendQueryOptions`: the set options in a fixed order.
fn append_query_options(out: &mut Vec<u16>, options: &QueryOptions) {
    let mut values: Vec<String> = Vec::new();
    match options.traversal {
        Traversal::Default => {}
        Traversal::Ok => values.push("traversal OK".to_owned()),
        Traversal::Warn => values.push("traversal WARN".to_owned()),
        Traversal::Fail => values.push("traversal FAIL".to_owned()),
    }
    if let Some(name) = &options.index_name {
        values.push(format!("index name [{name}]"));
    }
    if let Some(tag) = &options.index_tag {
        values.push(format!("index tag [{tag}]"));
    }
    if let Some(offset) = options.offset {
        values.push(format!("offset {offset}"));
    }
    if let Some(limit) = options.limit {
        values.push(format!("limit {limit}"));
    }
    if let Some(count) = options.prefetch_count {
        values.push(format!("prefetches {count}"));
    }
    if !options.prefetch.is_empty() {
        let list: Vec<String> = options
            .prefetch
            .iter()
            .map(|item| message_text(&escape_string_literal(&units(item))))
            .collect();
        values.push(format!("prefetch ({})", list.join(", ")));
    }
    out.extend(units(" option("));
    out.extend(units(&values.join(", ")));
    out.push(u16::from(b')'));
}

/// `Statement.appendXPathAsComment`: every `*/` becomes `* /`.
fn append_xpath_as_comment(out: &mut Vec<u16>, xpath: &[u16]) {
    out.extend(units(" /* xpath: "));
    let mut index = 0;
    while index < xpath.len() {
        if xpath[index] == u16::from(b'*') && xpath.get(index + 1) == Some(&u16::from(b'/')) {
            out.extend(units("* /"));
            index += 2;
        } else {
            out.push(xpath[index]);
            index += 1;
        }
    }
    out.extend(units(" */"));
}

/// `Expression.optimize()` (QL §7.5, §7.8 step 2): `and` and `or` optimise
/// their sides; `x = 1 or x = 2` becomes `x in(1, 2)` unless the common
/// left part ends with `[jcr:primaryType]` (`NODETYPE_UNION`).
pub(super) fn optimize_expression(
    expr: &Expr,
    settings: &Settings,
    selectors: &Selectors,
) -> Result<Expr, QueryError> {
    let Kind::Condition {
        left: Some(left),
        operator,
        right: Some(right),
        ..
    } = &expr.kind
    else {
        return Ok(Rc::clone(expr));
    };
    match *operator {
        "and" => {
            let l = optimize_expression(left, settings, selectors)?;
            let r = optimize_expression(right, settings, selectors)?;
            if !Rc::ptr_eq(&l, left) || !Rc::ptr_eq(&r, right) {
                return Ok(Expression::and(l, r));
            }
            Ok(Rc::clone(expr))
        }
        "or" => {
            let l = optimize_expression(left, settings, selectors)?;
            let r = optimize_expression(right, settings, selectors)?;
            if !Rc::ptr_eq(&l, left) || !Rc::ptr_eq(&r, right) {
                return optimize_expression(&Expression::or(l, r), settings, selectors);
            }
            let Some(common_left) = expr.common_left_part(selectors)? else {
                // (other > 0 or x = 1) or x = 2 → other > 0 or (x = 1 or x = 2)
                if let Kind::Condition {
                    left: Some(l1),
                    operator: "or",
                    right: Some(l2),
                    ..
                } = &left.kind
                {
                    let or_right = Expression::or(Rc::clone(l2), Rc::clone(right));
                    let o2 = optimize_expression(&or_right, settings, selectors)?;
                    if !Rc::ptr_eq(&o2, &or_right) {
                        return Ok(Expression::or(Rc::clone(l1), o2));
                    }
                }
                return Ok(Rc::clone(expr));
            };
            if let Kind::In {
                left: in_left,
                list,
            } = &left.kind
            {
                let added: Vec<Expr> = right
                    .right_list()
                    .unwrap_or_default()
                    .into_iter()
                    .flatten()
                    .collect();
                list.borrow_mut().extend(added);
                return Ok(Expression::new(Kind::In {
                    left: Rc::clone(in_left),
                    list: Rc::clone(list),
                }));
            }
            if settings.xpath_node_type_union && common_left.ends_with(&units("[jcr:primaryType]"))
            {
                return Ok(Rc::clone(expr));
            }
            let mut list: Vec<Expr> = left
                .right_list()
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .collect();
            list.extend(right.right_list().unwrap_or_default().into_iter().flatten());
            let Some(le) = left.left() else {
                return Ok(Rc::clone(expr));
            };
            Ok(Expression::new(Kind::In {
                left: Rc::clone(le),
                list: Rc::new(std::cell::RefCell::new(list)),
            }))
        }
        _ => Ok(Rc::clone(expr)),
    }
}
