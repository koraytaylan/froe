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

use super::iso9075;
use super::tokenizer::{java_trim, message_text, units};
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

/// Every `Selector` object a conversion (with its union parts) created.
#[derive(Debug, Default)]
pub(super) struct Selectors(Vec<Selector>);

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

/// An `Expression` and the depth of its `and`/`or` tree (the tree bound).
#[derive(Debug)]
pub(super) struct Expression {
    /// What it is.
    pub(super) kind: Kind,
    /// How many `and`/`or` operators lie on the deepest path from here:
    /// a chain of n terms has n − 1. The other nodes — comparisons,
    /// `not(…)`, functions and an `in(…)` list, whose items sit side by
    /// side — add none: the parser's recursion bounds their nesting.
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
        let mut depth = children.iter().map(|child| child.depth).max().unwrap_or(0);
        match &kind {
            Kind::Condition {
                operator: "and" | "or",
                ..
            } => depth += 1,
            Kind::In { list, .. } => {
                // a flat list: its items side by side, not nested
                let items = list.borrow().iter().map(|item| item.depth).max();
                depth = depth.max(items.unwrap_or(0));
            }
            _ => {}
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
    /// an `in` condition; for `or`, the part both sides share, memoized
    /// across `cache`.
    pub(super) fn common_left_part_cached(
        expr: &Expr,
        selectors: &Selectors,
        cache: &mut CommonLeftCache,
    ) -> Result<Option<Vec<u16>>, QueryError> {
        if let Some(cached) = cache.get(expr) {
            return Ok(cached.clone());
        }
        let result = match &expr.kind {
            Kind::Condition {
                left: Some(left),
                operator: "=",
                ..
            }
            | Kind::In { left, .. } => Some(left.text(selectors)?),
            Kind::Condition {
                left: Some(left),
                operator: "or",
                right: Some(right),
                ..
            } => {
                if let Some(l) = Self::common_left_part_cached(left, selectors, cache)? {
                    or_common_left_part_cached(&l, right, selectors, cache)?
                } else {
                    None
                }
            }
            _ => None,
        };
        cache.insert(expr, result.clone());
        Ok(result)
    }

    /// `toString()`: the expression as SQL-2 text. A name compared with
    /// anything but a literal throws `IllegalArgumentException`, as Oak's
    /// `Condition.toString` does.
    pub(super) fn text(&self, selectors: &Selectors) -> Result<Vec<u16>, QueryError> {
        // Conditions recurse down `and`/`or` chains one level per term:
        // this frame and `condition_text`'s stay small.
        if let Kind::Condition {
            left,
            operator,
            right,
            precedence,
        } = &self.kind
        {
            return condition_text(
                left.as_ref(),
                operator,
                right.as_ref(),
                *precedence,
                selectors,
            );
        }
        self.operand_text(selectors)
    }

    /// [`Expression::text`] of anything but a condition.
    #[inline(never)]
    fn operand_text(&self, selectors: &Selectors) -> Result<Vec<u16>, QueryError> {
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

/// Memoized `common_left_part` results across one optimisation pass, keyed by
/// `Rc::as_ptr(expr) as usize` while retaining [`Expr`] for pointer stability.
#[derive(Default)]
pub(super) struct CommonLeftCache(std::collections::HashMap<usize, (Expr, Option<Vec<u16>>)>);

impl CommonLeftCache {
    pub(super) fn get(&self, expr: &Expr) -> Option<&Option<Vec<u16>>> {
        self.0
            .get(&(Rc::as_ptr(expr) as usize))
            .map(|(_, value)| value)
    }

    pub(super) fn insert(&mut self, expr: &Expr, value: Option<Vec<u16>>) {
        self.0
            .insert(Rc::as_ptr(expr) as usize, (Rc::clone(expr), value));
    }
}

/// `OrCondition.getCommonLeftPart()` once the left side's is known.
#[inline(never)]
fn or_common_left_part_cached(
    l: &[u16],
    right: &Expr,
    selectors: &Selectors,
    cache: &mut CommonLeftCache,
) -> Result<Option<Vec<u16>>, QueryError> {
    let r = Expression::common_left_part_cached(right, selectors, cache)?;
    Ok(r.filter(|r| r.as_slice() == l))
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
    let left_text = match left {
        None => None,
        Some(left) => Some(left.text(selectors)?),
    };
    condition_text_after_left(left, left_text, operator, right, precedence, selectors)
}

/// [`condition_text`] once the left side is rendered.
#[inline(never)]
fn condition_text_after_left(
    left: Option<&Expr>,
    left_text: Option<Vec<u16>>,
    operator: &str,
    right: Option<&Expr>,
    precedence: u8,
    selectors: &Selectors,
) -> Result<Vec<u16>, QueryError> {
    let (left_text, left_is_name) = match (left, left_text) {
        (Some(left), Some(mut text)) => {
            let is_name = left.is_name();
            if left.precedence() < precedence {
                text = parenthesised(text);
            }
            (text, is_name)
        }
        _ => (Vec::new(), false),
    };
    let mut impossible = false;
    let right_text = match right {
        None => Vec::new(),
        Some(right) => {
            let mut text = if left_is_name && operator != "like" {
                let Kind::Literal { raw, .. } = &right.kind else {
                    let shown = right.text(selectors)?;
                    let mut message = crate::query::model::values::JavaText::from(
                        "Can only compare a name against a string literal, not ",
                    );
                    message.push_text(&crate::query::model::values::JavaText::from_units(&shown));
                    return Err(QueryError::new(ILLEGAL_ARGUMENT_EXCEPTION, message));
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
                text = parenthesised(text);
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

/// `String.equalsIgnoreCase`: froe's shared port, which compares code
/// point by code point.
fn equals_ignore_case(a: &[u16], b: &[u16]) -> bool {
    crate::java::equals_ignore_case_utf16(a, b)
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
    /// How deep the union tree is: 0 for a plain statement, else one more
    /// than its deeper side. Oak's `UnionStatement.toString` and
    /// `optimize` recurse this deep.
    pub(super) union_depth: usize,
    /// How many unions the statement holds, all levels together: the
    /// image overflows its stack converting and parsing a statement of
    /// 1024 union parts (task 1318, QL §13.5), however they nest.
    pub(super) unions: usize,
    /// The length of the statement's SQL-2 text in UTF-16 units, kept as
    /// the conversion builds it (a plain statement whose text throws
    /// counts 0: rendering it again throws the same exception).
    pub(super) units: usize,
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

/// `" union "`, between the two sides of a union.
const UNION: &str = " union ";

impl Statement {
    /// `new UnionStatement(s1, s2)`: no flags, order, options or comment
    /// of its own yet.
    pub(super) fn union(s1: Self, s2: Self) -> Self {
        Self {
            union_depth: 1 + s1.union_depth.max(s2.union_depth),
            unions: 1 + s1.unions + s2.unions,
            units: s1.units + UNION.len() + s2.units,
            body: Body::Union(Box::new(s1), Box::new(s2)),
            ..Self::default()
        }
    }

    /// Recounts [`Statement::units`] after the statement's own flags,
    /// order, options or comment changed (its sides are counted already).
    pub(super) fn recount(&mut self, arena: &Selectors) {
        self.units = match &self.body {
            Body::Select { .. } => self.text(arena).map_or(0, |text| text.len()),
            Body::Union(s1, s2) => {
                let mut own = Vec::new();
                self.write_prefix(&mut own);
                // An order that throws is rendered by its left side first.
                let _ = self.write_tail(arena, &mut own);
                s1.units + UNION.len() + s2.units + own.len()
            }
        };
    }

    /// `Statement.toString()` / `UnionStatement.toString()`.
    pub(super) fn text(&self, arena: &Selectors) -> Result<Vec<u16>, QueryError> {
        let mut out = Vec::new();
        self.write_text(arena, &mut out)?;
        Ok(out)
    }

    /// [`Statement::text`], appended to `out`. The left spine of a union
    /// tree (Oak's `s1` recursion) is walked iteratively; only the right
    /// sides recurse, as deep as the path unions nest.
    pub(super) fn write_text(
        &self,
        arena: &Selectors,
        out: &mut Vec<u16>,
    ) -> Result<(), QueryError> {
        let mut spine = vec![self];
        let mut node = self;
        while let Body::Union(s1, _) = &node.body {
            node = s1;
            spine.push(node);
        }
        for statement in &spine {
            statement.write_prefix(out);
        }
        node.write_select(arena, out)?;
        node.write_tail(arena, out)?;
        for statement in spine.iter().rev().skip(1) {
            if let Body::Union(_, s2) = &statement.body {
                out.extend(units(UNION));
                s2.write_text(arena, out)?;
            }
            statement.write_tail(arena, out)?;
        }
        Ok(())
    }

    /// `explain ` and `measure `.
    fn write_prefix(&self, out: &mut Vec<u16>) {
        if self.explain {
            out.extend(units("explain "));
        }
        if self.measure {
            out.extend(units("measure "));
        }
    }

    /// A plain statement's `select … from … where …`.
    fn write_select(&self, arena: &Selectors, out: &mut Vec<u16>) -> Result<(), QueryError> {
        let Body::Select {
            column_selector,
            column_list,
            selectors,
            where_clause,
        } = &self.body
        else {
            return Ok(());
        };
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
        }
        for expr in column_list {
            out.extend(units(", "));
            out.extend(expr.text(arena)?);
            if several {
                out.extend(units(" as ["));
                out.extend(expr.column_alias_name(arena)?);
                out.push(u16::from(b']'));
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
        Ok(())
    }

    /// ` order by …`, ` option(…)` and the `XPath` comment.
    fn write_tail(&self, arena: &Selectors, out: &mut Vec<u16>) -> Result<(), QueryError> {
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
            append_query_options(out, options);
        }
        if let Some(xpath) = &self.xpath_query {
            append_xpath_as_comment(out, xpath);
        }
        Ok(())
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

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
