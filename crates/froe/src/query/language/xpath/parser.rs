//! `XPathToSQL2Converter.convertToStatement` and its helpers: the location
//! path, selectors, predicates, operands, functions, `order by`,
//! `option(…)` and path unions (QL §7.2–§7.7, §7.10).
//!
//! The converter refuses past three bounds ([`Limits`](super::Limits)), none of them
//! below where Oak itself fails:
//!
//! - **Parser recursion** (`R-query-stack-depth`, ARCHITECTURE invariant
//!   5): one level per nested `(…)` or `not(…)` constraint, function
//!   argument or `+n`, and per nested path union (each part is a full
//!   conversion run inside the one that split it). Oak's parser recurses
//!   here; `n` levels answer at a bound of `n`.
//! - **Tree depth** (`R-query-stack-depth`): the `and`/`or` operators on
//!   a condition's deepest path and the statements of a union — the
//!   left-deep trees Oak builds in loops, without parser recursion, per
//!   `and`/`or` chain, `|` list or OR → UNION split. Oak recurses over them
//!   in `Condition.toString`, `AndCondition.optimize`, `OrCondition.optimize`
//!   (called at each chain's end and every 100 `or` terms),
//!   `getCommonLeftPart` and `UnionStatement.toString`. A same-operand `=`
//!   chain is folded into one flat `in(…)` at each optimisation (QL §7.8),
//!   so it is answered at any length, as Oak answers it (QL §13.5). froe
//!   walks a union's left spine iteratively and the condition chains on a
//!   stack sized for the bound (`super::convert`).
//! - **Converted size** (`R-query-heap`): the UTF-16 units of the SQL-2
//!   text, all union parts together. `n` path unions in a row convert 2ⁿ
//!   statements; Oak's outcome past its heap is an `OutOfMemoryError`.

use std::rc::Rc;

use super::iso9075;
use super::optimise::optimize_expression;
use super::render::ILLEGAL_ARGUMENT_EXCEPTION;
use super::render::{
    Body, Expr, Expression, Kind, Order, Selector, SelectorId, Selectors, Statement,
};
use super::tokenizer::{TokenType, Tokenizer, java_trim, message_text, units};
use super::limits::{FUNCTION, NOT, PARENS};
use super::{Limits, too_deep_condition, too_large, too_many_statements};
use crate::query::language::nesting::Spent;
use crate::query::QueryError;
use crate::query::model::settings::Settings;

/// The refusal past the nesting bound.
const STACK_DEPTH: &str = "R-query-stack-depth";

/// One `XPathToSQL2Converter`'s parse state.
pub(super) struct Converter<'a> {
    /// The image's settings.
    settings: &'a Settings,
    /// The bounds refused past.
    limits: Limits,
    /// Every selector of the conversion, its union parts' included.
    pub(super) arena: &'a mut Selectors,
    /// The tokenizer (created by `initialize`).
    tok: Tokenizer,
    /// `currentSelector`.
    current: SelectorId,
    /// `selectors`.
    selectors: Vec<SelectorId>,
    /// The stack the parser recursion has spent so far (the enclosing
    /// conversions' included).
    depth: Spent,
}

/// `PathUtils.concat(parent, sub)`.
fn concat(parent: &[u16], sub: &[u16]) -> Result<Vec<u16>, QueryError> {
    if parent.is_empty() {
        return Ok(sub.to_vec());
    }
    if sub.is_empty() {
        return Ok(parent.to_vec());
    }
    if sub[0] == u16::from(b'/') {
        return Err(QueryError::new(
            ILLEGAL_ARGUMENT_EXCEPTION,
            format!("Cannot append absolute path {}", message_text(sub)),
        ));
    }
    let mut path = parent.to_vec();
    if parent != [u16::from(b'/')] {
        path.push(u16::from(b'/'));
    }
    path.extend_from_slice(sub);
    Ok(path)
}

/// `PathUtils.isAbsolute(path)`.
fn is_absolute(path: &[u16]) -> bool {
    path.first() == Some(&u16::from(b'/'))
}

impl<'a> Converter<'a> {
    /// A converter at nesting `depth`, sharing `arena`.
    pub(super) fn new(
        settings: &'a Settings,
        limits: Limits,
        arena: &'a mut Selectors,
        depth: Spent,
    ) -> Self {
        let current = arena.add(Selector::default());
        Self {
            settings,
            limits,
            arena,
            tok: Tokenizer::placeholder(),
            current,
            selectors: Vec::new(),
            depth,
        }
    }

    /// Enters one level of construct `kind` ([`PARENS`], [`NOT`] or
    /// [`FUNCTION`]), refusing past the stack the bounds allow.
    fn enter(&mut self, kind: usize) -> Result<(), QueryError> {
        let nesting = self.limits.nesting;
        let Some(depth) = nesting.enter(self.depth, kind) else {
            return Err(QueryError::refused(
                STACK_DEPTH,
                format!(
                    "the XPath statement nests deeper than the stack Oak has in the image \
                     ({} parentheses, {} not(…) or {} functions alone)",
                    nesting.bound(PARENS),
                    nesting.bound(NOT),
                    nesting.bound(FUNCTION)
                ),
            ));
        };
        self.depth = depth;
        Ok(())
    }

    /// Leaves one level of construct `kind`.
    fn leave(&mut self, kind: usize) {
        self.depth = self.limits.nesting.leave(self.depth, kind);
    }

    /// `parse` one nesting level of construct `kind` down: `(…)`,
    /// `not(…)`, a function argument or the number after `+`.
    fn nested(
        &mut self,
        kind: usize,
        parse: fn(&mut Self) -> Result<Expr, QueryError>,
    ) -> Result<Expr, QueryError> {
        self.enter(kind)?;
        let result = parse(self)?;
        self.leave(kind);
        Ok(result)
    }

    /// `expr`, refused if its tree is deeper than the bound.
    fn checked(&self, expr: Expr) -> Result<Expr, QueryError> {
        if expr.depth > self.limits.condition_depth {
            return Err(too_deep_condition(&self.limits));
        }
        Ok(expr)
    }

    /// `statement`, refused past the size bound or past
    /// [`Limits::path_statements`], its path unions' statements all
    /// together.
    fn checked_statement(&self, statement: Statement) -> Result<Statement, QueryError> {
        if statement.unions >= self.limits.path_statements {
            return Err(too_many_statements(self.limits.path_statements));
        }
        if statement.units > self.limits.converted_units {
            return Err(too_large(&self.limits));
        }
        Ok(statement)
    }

    /// `Expression.and(old, add)`, depth-checked.
    fn and(&self, old: Option<Expr>, add: Option<Expr>) -> Result<Option<Expr>, QueryError> {
        Expression::and_optional(old, add)
            .map(|expr| self.checked(expr))
            .transpose()
    }

    fn sel(&mut self) -> &mut Selector {
        self.arena.get_mut(self.current)
    }

    fn read_if(&mut self, token: &'static str) -> Result<bool, QueryError> {
        self.tok.read_if(token)
    }

    fn read_expected(&mut self, token: &'static str) -> Result<(), QueryError> {
        self.tok.read_expected(token)
    }

    fn syntax_error(&self) -> QueryError {
        self.tok.syntax_error_listing_expected()
    }

    /// `readPathSegment`: an identifier, ISO 9075-decoded.
    fn read_path_segment(&mut self) -> Result<Vec<u16>, QueryError> {
        Ok(iso9075::decode(&self.tok.read_identifier()?))
    }

    /// `convertToStatement(query)`.
    pub(super) fn convert_to_statement(&mut self, query: &[u16]) -> Result<Statement, QueryError> {
        let mut query = java_trim(query).to_vec();
        let mut statement = Statement::default();
        if query.starts_with(&units("explain ")) {
            query = java_trim(&query[7..]).to_vec();
            statement.explain = true;
        }
        if query.starts_with(&units("measure")) {
            query = java_trim(&query[7..]).to_vec();
            statement.measure = true;
        }
        if query.is_empty() {
            query = units("//jcr:root");
        }
        statement.xpath_query = Some(query.clone());
        self.tok = Tokenizer::new(&query)?;
        self.tok.expected = Some(Vec::new());
        self.tok.read()?;
        if self.tok.token_type == TokenType::End {
            return Err(self.tok.syntax_error(Some("the query may not be empty")));
        }
        self.sel().name = u16::from(b'a');
        // Whether `pathPattern` is still empty: only before the first step.
        let mut path_pattern_empty = true;
        let mut start_of_query = true;
        let mut column_list: Vec<Expr> = Vec::new();
        loop {
            let Some(shortcut) = self.read_axis(start_of_query, &mut path_pattern_empty)? else {
                break;
            };
            let start_parse_index = self.tok.parse_index;
            if !shortcut && self.read_node_test(&mut column_list)? {
                return self.convert_to_union(&query, &statement, start_parse_index - 1);
            }
            if self.read_if("[")? {
                loop {
                    let condition = self.parse_constraint()?;
                    let old = self.sel().condition.take();
                    self.sel().condition = self.and(old, Some(condition))?;
                    self.read_expected("]")?;
                    if !self.read_if("[")? {
                        break;
                    }
                }
            }
            start_of_query = false;
            self.next_selector(false)?;
        }
        self.finish(statement, column_list)
    }

    /// The `/`, `//` or `/jcr:root` before a step: `None` at the end of
    /// the path, else whether it was the `/jcr:root` shortcut.
    fn read_axis(
        &mut self,
        start_of_query: bool,
        path_pattern_empty: &mut bool,
    ) -> Result<Option<bool>, QueryError> {
        if !self.read_if("/")? {
            if !start_of_query {
                return Ok(None);
            }
            // A relative query is a child of the root.
            let sel = self.sel();
            sel.path = units("/");
            sel.is_child = true;
        } else if self.read_if("jcr:root")? {
            if !*path_pattern_empty {
                return Err(self
                    .tok
                    .syntax_error(Some("jcr:root needs to be at the beginning")));
            }
            *path_pattern_empty = false;
            self.sel().path = units("/");
            if !self.read_if("/")? {
                // "/jcr:root[condition]"
                return Ok(Some(true));
            }
            if self.read_if("/")? {
                self.sel().is_descendant = true;
            } else {
                self.sel().is_child = true;
            }
        } else if self.read_if("/")? {
            if self.arena.get(self.current).is_descendant {
                self.next_selector(true)?;
            }
            self.sel().is_descendant = true;
        } else if start_of_query {
            self.sel().path = units("/");
        } else {
            if self.arena.get(self.current).is_descendant {
                self.next_selector(true)?;
            }
            self.sel().is_child = true;
        }
        *path_pattern_empty = false;
        Ok(Some(false))
    }

    /// The step itself: `*`, a name, `text()`, `element(…)`, a property,
    /// `rep:excerpt(…)`, a column list, `.` or `..`. Returns whether the
    /// step is a parenthesised path union instead.
    fn read_node_test(&mut self, column_list: &mut Vec<Expr>) -> Result<bool, QueryError> {
        if self.read_if("*")? {
            let first = self.selectors.is_empty();
            let sel = self.sel();
            if !sel.is_descendant && first && sel.path.is_empty() {
                // the query "/*" is special
                sel.path = units("/");
            }
        } else if self.tok.token_type == TokenType::Identifier {
            let identifier = self.tok.read_identifier()?;
            if self.read_if("(")? {
                self.step_function(&identifier, column_list)?;
            } else {
                let name = iso9075::decode(&identifier);
                self.append_node_name(name)?;
            }
        } else if self.read_if("@")? {
            self.rewind_selector();
            column_list.push(self.read_property()?);
        } else if self.read_if("(")? {
            self.rewind_selector();
            loop {
                self.column_item(column_list)?;
                if !self.read_if("|")? {
                    break;
                }
            }
            return Ok(!self.read_if(")")?);
        } else if self.read_if(".")? {
            if self.read_if(".")? {
                let sel = self.sel();
                if sel.is_child {
                    sel.is_child = false;
                    sel.is_parent = true;
                } else {
                    sel.node_name = Some(units(".."));
                }
            } else if let Some(last) = self.selectors.pop() {
                // "a/./b" is "a/b": back to the previous selector
                self.current = last;
                let sel = self.sel();
                sel.condition = None;
                sel.join_condition = None;
            }
        } else {
            return Err(self.syntax_error());
        }
        Ok(false)
    }

    /// After the path: the column selector, `order by`, `option(…)`, the
    /// end, and the `where` clause (every selector's condition in order).
    fn finish(
        &mut self,
        mut statement: Statement,
        column_list: Vec<Expr>,
    ) -> Result<Statement, QueryError> {
        if self.selectors.is_empty() {
            self.next_selector(true)?;
        }
        self.current = *self.selectors.last().unwrap_or(&self.current);
        if self.selectors.len() == 1 {
            self.sel().only_selector = true;
        }
        if self.read_if("order")? {
            self.read_expected("by")?;
            loop {
                let expr = self.parse_expression()?;
                let descending = if self.read_if("descending")? {
                    true
                } else {
                    self.read_if("ascending")?;
                    false
                };
                statement.order_list.push(Order { expr, descending });
                if !self.read_if(",")? {
                    break;
                }
            }
        }
        if self.read_if("option")? {
            statement.query_options = Some(self.tok.read_options()?);
        }
        if !self.tok.token.is_empty() {
            return Err(self.tok.syntax_error(Some("<end>")));
        }
        let mut where_clause = None;
        for id in &self.selectors {
            let condition = self.arena.get(*id).condition.clone();
            where_clause = self.and(where_clause, condition)?;
        }
        statement.body = Body::Select {
            column_selector: self.current,
            column_list,
            selectors: self.selectors.clone(),
            where_clause,
        };
        statement.recount(self.arena);
        self.checked_statement(statement)
    }

    /// A step `identifier(`: `text()`, `element(…)` or `rep:excerpt(…)`.
    fn step_function(
        &mut self,
        identifier: &[u16],
        column_list: &mut Vec<Expr>,
    ) -> Result<(), QueryError> {
        if identifier == units("text") {
            self.sel().is_child = false;
            self.read_expected(")")?;
            let name = units("jcr:xmltext");
            if self.arena.get(self.current).is_descendant {
                self.sel().node_name = Some(name);
            } else {
                let path = concat(&self.arena.get(self.current).path, &name)?;
                self.sel().path = path;
            }
        } else if identifier == units("element") {
            if !self.read_if(")")? {
                if !self.read_if("*")? {
                    let name = self.read_path_segment()?;
                    self.append_node_name(name)?;
                }
                if self.read_if(",")? {
                    let node_type = self.tok.read_identifier()?;
                    self.sel().node_type = Some(node_type);
                }
                self.read_expected(")")?;
            }
        } else if identifier == units("rep:excerpt") {
            let name = if self.read_if(")")? {
                self.rewind_selector();
                units("rep:excerpt")
            } else if self.read_if(".")? {
                self.rewind_selector();
                self.read_expected(")")?;
                units("rep:excerpt")
            } else {
                let property = self.excerpt_argument()?;
                self.rewind_selector();
                self.read_expected(")")?;
                property
            };
            column_list.push(Expression::property(self.current, name, false));
        } else {
            return Err(self.syntax_error());
        }
        Ok(())
    }

    /// `rep:excerpt(expr)`'s or `rep:facet(expr)`'s argument: a property,
    /// whose column alias name becomes `rep:excerpt(<alias>)`.
    fn property_alias(&mut self) -> Result<Vec<u16>, QueryError> {
        let expr = self.parse_expression()?;
        if !matches!(expr.kind, Kind::Property { .. }) {
            return Err(self.syntax_error());
        }
        expr.column_alias_name(self.arena)
    }

    /// `rep:excerpt(<alias>)`.
    fn excerpt_argument(&mut self) -> Result<Vec<u16>, QueryError> {
        let alias = self.property_alias()?;
        let mut name = units("rep:excerpt(");
        name.extend(alias);
        name.push(u16::from(b')'));
        Ok(name)
    }

    /// One item of a `( … | … )` column list; anything else is skipped.
    fn column_item(&mut self, column_list: &mut Vec<Expr>) -> Result<(), QueryError> {
        if self.read_if("@")? {
            column_list.push(self.read_property()?);
        } else if self.read_if("rep:excerpt")? {
            self.read_expected("(")?;
            let name = if self.read_if(")")? {
                units("rep:excerpt")
            } else if self.read_if(".")? {
                self.read_expected(")")?;
                units("rep:excerpt")
            } else {
                let name = self.excerpt_argument()?;
                self.read_expected(")")?;
                name
            };
            column_list.push(Expression::property(self.current, name, false));
        } else if self.read_if("rep:spellcheck")? {
            self.read_expected("(")?;
            self.read_expected(")")?;
            column_list.push(Expression::property(
                self.current,
                units("rep:spellcheck()"),
                false,
            ));
        } else if self.read_if("rep:suggest")? {
            self.read_expected("(")?;
            self.read_if(".")?;
            self.read_expected(")")?;
            column_list.push(Expression::property(
                self.current,
                units("rep:suggest()"),
                false,
            ));
        } else if self.read_if("rep:facet")? {
            self.read_expected("(")?;
            let alias = self.property_alias()?;
            self.read_expected(")")?;
            self.rewind_selector();
            let mut name = units("rep:facet(");
            name.extend(alias);
            name.push(u16::from(b')'));
            column_list.push(Expression::property(self.current, name, false));
        }
        Ok(())
    }

    /// `appendNodeName(name)`.
    fn append_node_name(&mut self, name: Vec<u16>) -> Result<(), QueryError> {
        let first = self.selectors.is_empty();
        if !self.arena.get(self.current).is_child || !first {
            // A node name restriction (child mode keeps `isChild`).
            self.sel().node_name = Some(name);
        } else {
            let path = concat(&self.arena.get(self.current).path, &name)?;
            let sel = self.sel();
            sel.is_child = false;
            sel.path = path;
        }
        Ok(())
    }

    /// `rewindSelector()`: back to the previous selector for a property
    /// step, without its path, name and axis.
    fn rewind_selector(&mut self) {
        if let Some(last) = self.selectors.pop() {
            self.current = last;
            let sel = self.sel();
            sel.is_child = false;
            sel.is_descendant = false;
            sel.path.clear();
            sel.node_name = None;
        }
    }

    /// `nextSelector(force)`: closes the current step into a selector when
    /// it needs one (QL §7.4).
    fn next_selector(&mut self, force: bool) -> Result<(), QueryError> {
        let current = self.current;
        let previous = self.selectors.last().copied();
        let sel = self.arena.get(current).clone();
        let mut path = sel.path.clone();
        let mut condition = sel.condition.clone();
        let mut join_condition = None;
        if let Some(node_name) = &sel.node_name {
            let name =
                Expression::function("name", vec![Expression::new(Kind::SelectorExpr(current))]);
            let compare = Expression::condition(
                name,
                "=",
                Some(Expression::string(iso9075::encode(node_name))),
            );
            condition = self.and(condition, Some(compare))?;
        }
        let path_function = |name: &'static str, path: &[u16]| -> Result<Expr, QueryError> {
            let path = if is_absolute(path) {
                path.to_vec()
            } else {
                concat(&units("/"), path)?
            };
            Ok(Expression::function(
                name,
                vec![
                    Expression::new(Kind::SelectorExpr(current)),
                    Expression::string(path),
                ],
            ))
        };
        let join_function = |name: &'static str, first: SelectorId, second: SelectorId| {
            Expression::function(
                name,
                vec![
                    Expression::new(Kind::SelectorExpr(first)),
                    Expression::new(Kind::SelectorExpr(second)),
                ],
            )
        };
        if sel.is_descendant {
            match previous {
                None if !path.is_empty() => {
                    let c = path_function("isdescendantnode", &path)?;
                    condition = self.and(condition, Some(c))?;
                }
                None => {}
                Some(previous) => {
                    join_condition = Some(join_function("isdescendantnode", current, previous));
                }
            }
        } else if sel.is_parent {
            match previous {
                None => return Err(self.syntax_error()),
                Some(previous) => {
                    join_condition = Some(join_function("ischildnode", previous, current));
                }
            }
        } else if sel.is_child {
            match previous {
                None if !path.is_empty() => {
                    let c = path_function("ischildnode", &path)?;
                    condition = self.and(condition, Some(c))?;
                }
                None => {}
                Some(previous) => {
                    join_condition = Some(join_function("ischildnode", current, previous));
                }
            }
        } else if !force && condition.is_none() {
            // A child of a given path, such as "/test": extend the path.
        } else if is_absolute(&path) {
            let c = Expression::function(
                "issamenode",
                vec![
                    Expression::new(Kind::SelectorExpr(current)),
                    Expression::string(std::mem::take(&mut path)),
                ],
            );
            condition = self.and(condition, Some(c))?;
        }
        if force || condition.is_some() || join_condition.is_some() {
            let next_name = sel.name + 1;
            if next_name > u16::from(b'x') {
                return Err(self.tok.syntax_error(Some("too many joins")));
            }
            let join = self.and(sel.join_condition.clone(), join_condition)?;
            let sel = self.arena.get_mut(current);
            sel.condition = condition;
            sel.join_condition = join;
            self.selectors.push(current);
            self.current = self.arena.add(Selector {
                name: next_name,
                ..Selector::default()
            });
        }
        Ok(())
    }

    /// `parseConstraint()`: `or` chains, optimised every 100 terms and at
    /// the end.
    pub(super) fn parse_constraint(&mut self) -> Result<Expr, QueryError> {
        let mut a = self.parse_and()?;
        let mut count = 0_usize;
        while self.read_if("or")? {
            let b = self.parse_and()?;
            a = self.checked(Expression::or(a, b))?;
            count += 1;
            if count.is_multiple_of(100) {
                a = self.optimize(&a)?;
            }
        }
        self.optimize(&a)
    }

    /// `parseAnd()`.
    fn parse_and(&mut self) -> Result<Expr, QueryError> {
        let mut a = self.parse_condition()?;
        while self.read_if("and")? {
            let b = self.parse_condition()?;
            a = self.checked(Expression::and(a, b))?;
        }
        self.optimize(&a)
    }

    /// `Expression.optimize()`, depth-checked.
    fn optimize(&self, expr: &Expr) -> Result<Expr, QueryError> {
        let optimized = optimize_expression(expr, self.settings, self.arena)?;
        self.checked(optimized)
    }

    /// `parseCondition()`.
    fn parse_condition(&mut self) -> Result<Expr, QueryError> {
        let a = if self.read_if("fn:not")? || self.read_if("not")? {
            self.read_expected("(")?;
            let inner = self.nested(NOT, Self::parse_constraint)?;
            let a = match &inner.kind {
                Kind::Condition {
                    left: Some(left),
                    operator: "is not null",
                    ..
                } => Expression::condition(Rc::clone(left), "is null", None),
                _ => self.checked(Expression::function("not", vec![inner]))?,
            };
            self.read_expected(")")?;
            a
        } else if self.read_if("(")? {
            let a = self.nested(PARENS, Self::parse_constraint)?;
            self.read_expected(")")?;
            a
        } else {
            let e = self.parse_expression()?;
            if e.is_condition() {
                return Ok(e);
            }
            self.parse_comparison(e)?
        };
        self.optimize(&a)
    }

    /// `parseCondition(left)`: a comparison, or `is not null`.
    fn parse_comparison(&mut self, left: Expr) -> Result<Expr, QueryError> {
        let operator = if self.read_if("=")? {
            "="
        } else if self.read_if("<>")? || self.read_if("!=")? {
            "<>"
        } else if self.read_if("<")? {
            "<"
        } else if self.read_if(">")? {
            ">"
        } else if self.read_if("<=")? {
            "<="
        } else if self.read_if(">=")? {
            ">="
        } else {
            return self.checked(Expression::condition(left, "is not null", None));
        };
        let right = self.parse_expression()?;
        self.checked(Expression::condition(left, operator, Some(right)))
    }

    /// `parseExpression()`.
    fn parse_expression(&mut self) -> Result<Expr, QueryError> {
        if self.read_if("@")? {
            return self.read_property();
        }
        for value in [true, false] {
            if self.read_if(if value { "true" } else { "false" })? {
                if self.read_if("(")? {
                    self.read_expected(")")?;
                }
                return Ok(Expression::boolean(value));
            }
        }
        if self.read_if("$")? {
            return Ok(Expression::bind_variable(self.tok.read_identifier()?));
        }
        match self.tok.token_type {
            TokenType::Number => {
                let literal = Expression::number(self.tok.token.clone());
                self.tok.read()?;
                return Ok(literal);
            }
            TokenType::String => {
                let literal = Expression::string(self.tok.token.clone());
                self.tok.read()?;
                return Ok(literal);
            }
            _ => {}
        }
        if self.read_if("-")? {
            if self.tok.token_type != TokenType::Number {
                return Err(self.syntax_error());
            }
            let mut text = units("-");
            text.extend_from_slice(&self.tok.token);
            let literal = Expression::number(text);
            self.tok.read()?;
            return Ok(literal);
        }
        if self.read_if("+")? {
            if self.tok.token_type != TokenType::Number {
                return Err(self.syntax_error());
            }
            return self.nested(FUNCTION, Self::parse_expression);
        }
        self.parse_property_or_function()
    }

    /// `parsePropertyOrFunction()`.
    fn parse_property_or_function(&mut self) -> Result<Expr, QueryError> {
        let mut buff = Vec::new();
        let mut is_path = false;
        loop {
            if self.tok.token_type == TokenType::Identifier {
                buff.extend(self.read_path_segment()?);
            } else if self.read_if("*")? {
                buff.push(u16::from(b'*'));
                is_path = true;
            } else if self.read_if(".")? {
                buff.push(u16::from(b'.'));
                if self.read_if(".")? {
                    buff.push(u16::from(b'.'));
                }
                is_path = true;
            } else if self.read_if("@")? {
                if self.read_if("*")? {
                    buff.push(u16::from(b'*'));
                } else {
                    buff.extend(self.read_path_segment()?);
                }
                return Ok(Expression::property(self.current, buff, false));
            } else {
                break;
            }
            if self.read_if("/")? {
                is_path = true;
                buff.push(u16::from(b'/'));
            } else {
                break;
            }
        }
        if !is_path && self.read_if("(")? {
            return self.parse_function(&buff);
        }
        if !buff.is_empty() {
            if buff == [u16::from(b'.')] {
                return Ok(Expression::property(self.current, units("*"), false));
            }
            return Ok(Expression::property(self.current, buff, true));
        }
        Err(self.syntax_error())
    }

    /// `parseFunction(name)`, after the `(`.
    fn parse_function(&mut self, name: &[u16]) -> Result<Expr, QueryError> {
        let name = String::from_utf16_lossy(name);
        let current = self.current;
        let expr = match name.as_str() {
            "jcr:like" => {
                let left = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(",")?;
                let right = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(")")?;
                Expression::condition(left, "like", Some(right))
            }
            "jcr:contains" | "rep:similar" => {
                let left = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(",")?;
                let right = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(")")?;
                if name == "jcr:contains" {
                    Expression::new(Kind::Contains { left, right })
                } else {
                    Expression::new(Kind::Similar {
                        property: left,
                        path: right,
                    })
                }
            }
            "jcr:score" => {
                self.read_expected(")")?;
                Expression::function("score", vec![Expression::new(Kind::SelectorExpr(current))])
            }
            "xs:dateTime" => {
                let expr = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(")")?;
                Expression::new(Kind::Cast { expr, to: "date" })
            }
            "fn:coalesce" => {
                let first = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(",")?;
                let second = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(")")?;
                Expression::function("coalesce", vec![first, second])
            }
            "jcr:first" | "fn:lower-case" | "fn:upper-case" | "fn:string-length" => {
                let function = match name.as_str() {
                    "jcr:first" => "first",
                    "fn:lower-case" => "lower",
                    "fn:upper-case" => "upper",
                    _ => "length",
                };
                let param = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(")")?;
                Expression::function(function, vec![param])
            }
            "fn:name" | "fn:path" | "fn:local-name" => {
                if !self.read_if(")")? {
                    self.read_expected(".")?;
                    self.read_expected(")")?;
                }
                let function = match name.as_str() {
                    "fn:name" => "name",
                    "fn:path" => "path",
                    _ => "localname",
                };
                Expression::function(function, vec![Expression::new(Kind::SelectorExpr(current))])
            }
            "jcr:deref" => return Err(self.tok.syntax_error(Some("jcr:deref is not supported"))),
            "rep:native" => {
                let selector = self.arena.get(current).name;
                let language = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(",")?;
                let expression = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(")")?;
                Expression::new(Kind::Native {
                    selector,
                    language,
                    expression,
                })
            }
            "rep:spellcheck" | "rep:suggest" => {
                let term = self.nested(FUNCTION, Self::parse_expression)?;
                self.read_expected(")")?;
                Expression::new(if name == "rep:spellcheck" {
                    Kind::Spellcheck(term)
                } else {
                    Kind::Suggest(term)
                })
            }
            _ => {
                return Err(self.tok.syntax_error(Some(
                    "jcr:like | jcr:contains | jcr:score | xs:dateTime | fn:lower-case | fn:upper-case | jcr:first | fn:name | fn:local-name | fn:path | rep:similar | rep:spellcheck | rep:suggest",
                )));
            }
        };
        self.checked(expr)
    }

    /// `readProperty()`, after the `@`.
    fn read_property(&mut self) -> Result<Expr, QueryError> {
        if self.read_if("*")? {
            return Ok(Expression::property(self.current, units("*"), false));
        }
        let name = self.read_path_segment()?;
        Ok(Expression::property(self.current, name, false))
    }

    /// `convertToUnion(query, statement, startParseIndex)`: splits the
    /// parenthesised step at its top-level `|` and converts
    /// `begin + part + end` for each part with a fresh converter.
    fn convert_to_union(
        &mut self,
        query: &[u16],
        statement: &Statement,
        start_parse_index: usize,
    ) -> Result<Statement, QueryError> {
        let open = u16::from(b'(');
        let start = query[start_parse_index..]
            .iter()
            .position(|&unit| unit == open)
            .map_or(start_parse_index, |offset| start_parse_index + offset);
        let begin = &query[..start];
        let part_list = &query[start..];
        let mut scanner = Tokenizer::new(part_list)?;
        scanner.read()?;
        let mut last_or_index = scanner.parse_index;
        scanner.read_expected("(")?;
        let mut level = 0_i64;
        let mut parts: Vec<Vec<u16>> = Vec::new();
        let mut parse_index;
        loop {
            parse_index = scanner.parse_index;
            if scanner.read_if("(")? {
                level += 1;
            } else if scanner.read_if(")")? {
                let was = level;
                level -= 1;
                if was <= 0 {
                    break;
                }
            } else if scanner.read_if("|")? && level == 0 {
                parts.push(part_list[last_or_index..parse_index - 1].to_vec());
                last_or_index = parse_index;
            } else if scanner.token_type == TokenType::End {
                return Err(self.tok.syntax_error(Some("empty query or missing ')'")));
            } else {
                scanner.read()?;
            }
        }
        parts.push(part_list[last_or_index..parse_index - 1].to_vec());
        let end = &part_list[parse_index..];
        let mut result: Option<Statement> = None;
        let mut order_list = Vec::new();
        let mut query_options = None;
        self.enter(FUNCTION)?;
        for part in parts {
            let mut q = begin.to_vec();
            q.extend(part);
            q.extend_from_slice(end);
            let mut converter =
                Converter::new(self.settings, self.limits, &mut *self.arena, self.depth);
            let mut part_statement = converter.convert_to_statement(&q)?;
            order_list = std::mem::take(&mut part_statement.order_list);
            query_options = part_statement.query_options.take();
            part_statement.recount(self.arena);
            result = Some(match result {
                None => part_statement,
                Some(previous) => {
                    self.checked_statement(Statement::union(previous, part_statement))?
                }
            });
        }
        self.leave(FUNCTION);
        let mut result = result.unwrap_or_default();
        result.order_list = order_list;
        result.query_options = query_options;
        result.explain = statement.explain;
        result.measure = statement.measure;
        result.recount(self.arena);
        self.checked_statement(result)
    }
}
