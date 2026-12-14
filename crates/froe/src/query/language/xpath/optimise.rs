//! `Statement.optimize(convertOrToUnion)` (QL §7.8): dropping
//! `order by @jcr:score descending`, the selector node-type optimisation
//! and the OR → UNION split, under the image's settings (node-type
//! optimisation and union on, `MAX_UNION` 1000, `keepUnionOrder` off,
//! `FT_OAK-12007` off, so `convertOrToUnion` is true). The expression-level
//! `Expression.optimize`, which the parser itself calls (merging
//! `x = 1 or x = 2` into `in`), is [`optimize_expression`].
//!
//! Oak's statements are mutable objects that `optimize` changes in place
//! and returns, or replaces by a new `UnionStatement` carrying the same
//! fields; froe's are values, rebuilt as Oak's would read. Each union member
//! created from a split is optimised once before folding into the left-deep
//! union so accumulated leaves are not re-optimised quadratically.
//!
//! Depth: the expression optimisation recurses over the expression tree as
//! Oak's does, one frame per level of an `and`/`or` chain, on the stack the
//! converter sizes for [`Limits::condition_depth`]. The walks Oak recurses over
//! in this step — `getAllAndConditions`, `getMostSpecificNodeType`,
//! `addToUnionList` and `UnionStatement.optimize` — are iterative here. An
//! `and` tree this step builds and Oak then recurses over
//! (`new AndCondition(and.left, or.left)` over `pullOrRight`'s chain), and
//! the union tree it returns, are refused past [`Limits::condition_depth`]
//! (`and`/`or` operators) and [`Limits::union_statements`] (statements
//! along the deepest union) as
//! `R-query-stack-depth`, as the parser refuses the trees it builds. A
//! folded `in(…)` list is flat and never counts against it.
//! (`containsFullTextCondition` is never called in Oak 1.90.0.)

use std::rc::Rc;

use super::render::{Body, Expr, Expression, Kind, Order, SelectorId, Selectors, Statement};
use super::tokenizer::units;
use super::{Limits, too_deep_condition, too_many_statements};
use crate::query::QueryError;
use crate::query::model::settings::Settings;

/// `statement.optimize(!settings.isOptimizeXPathUnionEnabled())`; new
/// selectors (Oak's `new Selector(s)` copies) go into `arena`. The result's
/// [`Statement::units`] are counted afresh.
pub(super) fn optimise(
    statement: Statement,
    settings: &Settings,
    limits: Limits,
    arena: &mut Selectors,
) -> Result<Statement, QueryError> {
    let mut optimiser = Optimiser {
        settings,
        limits,
        arena,
        convert_or_to_union: !settings.optimize_xpath_union,
    };
    let result = optimiser.statement(statement)?;
    // `unions + 1` statements
    if result.unions >= limits.union_statements {
        return Err(too_many_statements(limits.union_statements));
    }
    Ok(recount(result, optimiser.arena))
}

/// What `Statement.optimize` reads besides the statement.
struct Optimiser<'a> {
    /// The image's settings.
    settings: &'a Settings,
    /// The bounds refused past.
    limits: Limits,
    /// Every selector of the conversion.
    arena: &'a mut Selectors,
    /// `convertOrToUnion`.
    convert_or_to_union: bool,
}

/// An entry of `addToUnionList`'s work: a condition, or the
/// `new AndCondition(left, right)` it builds once it reaches it.
enum Work {
    /// A condition.
    Condition(Expr),
    /// `new AndCondition(left, right)`.
    And(Expr, Expr),
}

impl Optimiser<'_> {
    /// `Statement.optimize` or `UnionStatement.optimize`.
    fn statement(&mut self, statement: Statement) -> Result<Statement, QueryError> {
        if matches!(statement.body, Body::Union(..)) {
            self.union(statement)
        } else {
            self.select(statement)
        }
    }

    /// `UnionStatement.optimize`: its own `order by @jcr:score descending`
    /// dropped (unless `keepUnionOrder`), then `s1` and `s2` optimised.
    /// The left spine (Oak's `s1` recursion) is walked iteratively, in
    /// Oak's order: each union's order down the spine, the leftmost
    /// statement, then each `s2` from the bottom up.
    fn union(&mut self, statement: Statement) -> Result<Statement, QueryError> {
        let mut spine: Vec<(Statement, Statement)> = Vec::new();
        let mut node = statement;
        loop {
            match std::mem::take(&mut node.body) {
                Body::Union(s1, s2) => {
                    if !self.settings.xpath_keep_union_order {
                        self.ignore_order_by_score_desc(&mut node.order_list)?;
                    }
                    spine.push((node, *s2));
                    node = *s1;
                }
                body @ Body::Select { .. } => {
                    node.body = body;
                    break;
                }
            }
        }
        let mut result = self.select(node)?;
        while let Some((header, s2)) = spine.pop() {
            let s2 = self.statement(s2)?;
            let mut union = Statement::union(result, s2);
            if union.unions >= self.limits.union_statements {
                return Err(too_many_statements(self.limits.union_statements));
            }
            union.explain = header.explain;
            union.measure = header.measure;
            union.order_list = header.order_list;
            union.query_options = header.query_options;
            union.xpath_query = header.xpath_query;
            result = union;
        }
        Ok(result)
    }

    /// `Statement.optimize` of a plain statement (QL §7.8 steps 1–6).
    fn select(&mut self, mut statement: Statement) -> Result<Statement, QueryError> {
        self.ignore_order_by_score_desc(&mut statement.order_list)?;
        let Body::Select {
            column_selector,
            column_list,
            selectors,
            where_clause: Some(where_clause),
        } = &mut statement.body
        else {
            return Ok(statement);
        };
        let optimised = optimize_expression(where_clause, self.settings, self.arena)?;
        *where_clause = Rc::clone(&optimised);
        self.optimize_selector_node_types(selectors, &optimised);
        if !self.convert_or_to_union {
            return Ok(statement);
        }
        let Some(members) = self.union_list(&optimised)? else {
            // too many union members: the statement stays whole
            return Ok(statement);
        };
        if members.len() == 1 {
            return Ok(statement);
        }
        if members.len() > self.limits.union_statements {
            return Err(too_many_statements(self.limits.union_statements));
        }
        let (column_selector, column_list, selectors) =
            (*column_selector, column_list.clone(), selectors.clone());
        let mut union: Option<Statement> = None;
        for member in members {
            let copy = self.arena.get(column_selector).clone();
            let column_selector = self.arena.add(copy);
            let selectors: Vec<SelectorId> = selectors
                .iter()
                .map(|&id| {
                    let copy = self.arena.get(id).clone();
                    self.arena.add(copy)
                })
                .collect();
            let s = Statement {
                body: Body::Select {
                    column_selector,
                    column_list: column_list.clone(),
                    selectors,
                    where_clause: Some(member),
                },
                ..Statement::default()
            };
            let s = self.statement(s)?;
            union = Some(match union {
                None => s,
                Some(acc) => {
                    let union = Statement::union(acc, s);
                    if union.unions >= self.limits.union_statements {
                        return Err(too_many_statements(self.limits.union_statements));
                    }
                    union
                }
            });
        }
        let Some(mut union) = union else {
            return Ok(statement);
        };
        union.order_list = statement.order_list;
        union.xpath_query = statement.xpath_query;
        union.measure = statement.measure;
        union.explain = statement.explain;
        union.query_options = statement.query_options;
        Ok(union)
    }

    /// `Statement.ignoreOrderByScoreDesc`: an order list of exactly one
    /// descending item rendering as `[jcr:score]` is emptied.
    fn ignore_order_by_score_desc(&self, order_list: &mut Vec<Order>) -> Result<(), QueryError> {
        if let [order] = order_list.as_slice()
            && order.descending
            && order.expr.text(self.arena)? == units("[jcr:score]")
        {
            order_list.clear();
        }
        Ok(())
    }

    /// `optimizeSelectorNodeTypes` (QL §7.8.1): a selector without a node
    /// type, or of `nt:base`, takes `where`'s most specific node type, read
    /// for that selector only when there are several.
    fn optimize_selector_node_types(&mut self, selectors: &[SelectorId], where_clause: &Expr) {
        if !self.settings.xpath_node_type_optimization {
            return;
        }
        let nt_base = units("nt:base");
        for &id in selectors {
            let selector = self.arena.get(id);
            if selector
                .node_type
                .as_ref()
                .is_some_and(|node_type| *node_type != nt_base)
            {
                continue;
            }
            let selector_name = (selectors.len() != 1).then_some(selector.name);
            if let Some(node_type) =
                most_specific_node_type(where_clause, selector_name, self.arena)
            {
                self.arena.get_mut(id).node_type = Some(node_type);
            }
        }
    }

    /// `addToUnionList(where, unionList)` (QL §7.8.2–§7.8.3), in Oak's
    /// order; `None` once it would pass `MAX_UNION` members
    /// (`TOO_MANY_UNION`).
    fn union_list(&self, where_clause: &Expr) -> Result<Option<Vec<Expr>>, QueryError> {
        let mut members = Vec::new();
        let mut work = vec![Work::Condition(Rc::clone(where_clause))];
        while let Some(item) = work.pop() {
            let condition = match item {
                Work::Condition(condition) => condition,
                Work::And(left, right) => {
                    let and = Expression::and(left, right);
                    if and.depth > self.limits.condition_depth {
                        return Err(too_deep_condition(&self.limits));
                    }
                    and
                }
            };
            match &condition.kind {
                Kind::Condition {
                    left: Some(left),
                    operator: "or",
                    right: Some(right),
                    ..
                } => {
                    work.push(Work::Condition(Rc::clone(right)));
                    work.push(Work::Condition(Rc::clone(left)));
                    continue;
                }
                Kind::Condition {
                    operator: "and", ..
                } => {
                    if let Some((left, (or_left, or_right))) = pull_or_right(&condition) {
                        work.push(Work::And(Rc::clone(&left), or_right));
                        work.push(Work::And(left, or_left));
                        continue;
                    }
                }
                _ => {}
            }
            if members.len() > self.settings.max_union {
                return Ok(None);
            }
            members.push(condition);
        }
        Ok(Some(members))
    }
}

/// `Expression.getMostSpecificNodeType(selectorName)`: the raw text of the
/// first `[jcr:primaryType] = <literal>` in `and` order (on the selector
/// named, if one is), else `None`; `or` and every other expression give
/// `None`.
fn most_specific_node_type(
    expr: &Expr,
    selector_name: Option<u16>,
    selectors: &Selectors,
) -> Option<Vec<u16>> {
    let primary_type = units("jcr:primaryType");
    let mut stack = vec![expr];
    while let Some(expr) = stack.pop() {
        let Kind::Condition {
            left: Some(left),
            operator,
            right: Some(right),
            ..
        } = &expr.kind
        else {
            continue;
        };
        match *operator {
            "and" => {
                stack.push(right);
                stack.push(left);
            }
            "=" => {
                if let (Kind::Property { selector, name, .. }, Kind::Literal { raw, .. }) =
                    (&left.kind, &right.kind)
                    && *name == primary_type
                    && selector_name.is_none_or(|wanted| wanted == selectors.get(*selector).name)
                {
                    return Some(raw.clone());
                }
            }
            _ => {}
        }
    }
    None
}

/// `AndCondition.pullOrRight()` when it finds an `or`: the `and` terms
/// flattened (`getAllAndConditions`), the first `or` among them moved to
/// the right and the others `and`-ed in order on the left. Gives the
/// result's left side and its `or`'s two sides; `None` without an `or`
/// term (Oak's result then ends in a non-`or`, which `addToUnionList`
/// discards).
fn pull_or_right(and: &Expr) -> Option<(Expr, (Expr, Expr))> {
    let mut or: Option<(Expr, Expr)> = None;
    let mut result: Option<Expr> = None;
    for term in all_and_conditions(and) {
        if or.is_none()
            && let Kind::Condition {
                left: Some(left),
                operator: "or",
                right: Some(right),
                ..
            } = &term.kind
        {
            or = Some((Rc::clone(left), Rc::clone(right)));
            continue;
        }
        result = Some(match result {
            None => term,
            Some(result) => Expression::and(result, term),
        });
    }
    Some((result?, or?))
}

/// `AndCondition.getAllAndConditions()`: the terms of an `and` tree, left
/// to right.
fn all_and_conditions(and: &Expr) -> Vec<Expr> {
    let mut terms = Vec::new();
    let mut stack = vec![Rc::clone(and)];
    while let Some(expr) = stack.pop() {
        if let Kind::Condition {
            left: Some(left),
            operator: "and",
            right: Some(right),
            ..
        } = &expr.kind
        {
            stack.push(Rc::clone(right));
            stack.push(Rc::clone(left));
        } else {
            terms.push(expr);
        }
    }
    terms
}

/// `statement` with [`Statement::units`] counted afresh, its left spine
/// walked iteratively.
fn recount(statement: Statement, arena: &Selectors) -> Statement {
    let mut spine: Vec<(Statement, Statement)> = Vec::new();
    let mut node = statement;
    loop {
        match std::mem::take(&mut node.body) {
            Body::Union(s1, s2) => {
                spine.push((node, *s2));
                node = *s1;
            }
            body @ Body::Select { .. } => {
                node.body = body;
                break;
            }
        }
    }
    node.recount(arena);
    let mut result = node;
    while let Some((mut header, s2)) = spine.pop() {
        let s2 = recount(s2, arena);
        header.body = Body::Union(Box::new(result), Box::new(s2));
        header.recount(arena);
        result = header;
    }
    result
}

/// `Expression.optimize()` (QL §7.5, §7.8 step 2): `and` and `or` optimise
/// their sides; `x = 1 or x = 2` becomes `x in(1, 2)` unless the common
/// left part ends with `[jcr:primaryType]` (`NODETYPE_UNION`).
pub(super) fn optimize_expression(
    expr: &Expr,
    settings: &Settings,
    selectors: &Selectors,
) -> Result<Expr, QueryError> {
    // `and`/`or` chains recurse one level per term: this frame stays small.
    let Kind::Condition {
        left: Some(left),
        operator: operator @ ("and" | "or"),
        right: Some(right),
        ..
    } = &expr.kind
    else {
        return Ok(Rc::clone(expr));
    };
    let l = optimize_expression(left, settings, selectors)?;
    optimize_after_left(expr, (left, l), operator, right, settings, selectors)
}

/// [`optimize_expression`] of an `and` or `or` once its left side is
/// optimised (`l`).
#[inline(never)]
fn optimize_after_left(
    expr: &Expr,
    (left, l): (&Expr, Expr),
    operator: &str,
    right: &Expr,
    settings: &Settings,
    selectors: &Selectors,
) -> Result<Expr, QueryError> {
    let r = optimize_expression(right, settings, selectors)?;
    let changed = !Rc::ptr_eq(&l, left) || !Rc::ptr_eq(&r, right);
    if operator == "and" {
        return Ok(if changed {
            Expression::and(l, r)
        } else {
            Rc::clone(expr)
        });
    }
    if changed {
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
    if settings.xpath_node_type_union && common_left.ends_with(&units("[jcr:primaryType]")) {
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::parser::Converter;
    use super::super::render::Selectors;
    use super::super::tokenizer::PARSE_EXCEPTION;
    use super::super::{Limits, convert, convert_with};
    use crate::query::QueryError;
    use crate::query::language::nesting::Spent;
    use crate::query::model::settings::Settings;

    /// Java's `String.trim()`.
    fn java_trim(text: &str) -> &str {
        text.trim_matches(|c: char| c <= ' ')
    }

    /// `AbstractQueryTest.ContinueLineReader`: a line followed by lines
    /// starting with a space is one line, joined by `\n` and trimmed.
    fn logical_lines(text: &str) -> Vec<String> {
        let mut lines = text.lines().peekable();
        let mut out = Vec::new();
        while let Some(line) = lines.next() {
            let mut line = line.to_owned();
            if !java_trim(&line).is_empty() {
                while let Some(next) = lines.next_if(|next| next.starts_with(' ')) {
                    line = java_trim(&format!("{}\n{next}", java_trim(&line))).to_owned();
                }
            }
            out.push(line);
        }
        out
    }

    /// `AbstractQueryTest.formatSQL`.
    fn format_sql(sql: &str) -> String {
        let mut sql = sql.to_owned();
        let mut start = 0;
        while let Some(index) = sql
            .get(start..)
            .and_then(|rest| rest.find("/* "))
            .map(|at| at + start)
        {
            let end = sql[index..]
                .find(" */")
                .map(|at| at + index)
                .expect("a closed comment");
            sql = format!(
                "{}\n  /* xpath ... {}",
                java_trim(&sql[..index]),
                java_trim(&sql[end..])
            );
            sql = java_trim(&sql).to_owned();
            start = index + 7;
        }
        for word in [
            "union select ",
            "from ",
            "where ",
            "inner join ",
            "on ",
            "and ",
            "or ",
            "order by ",
        ] {
            sql = sql.replace(&format!(" {word}"), &format!("\n  {word}"));
        }
        sql
    }

    /// Converts `xpath` step by step and checks the optimised statement's
    /// [`Statement::units`](super::super::render::Statement::units)
    /// against its rendered text.
    fn check_units(xpath: &str) {
        let settings = Settings::IMAGE;
        let mut arena = Selectors::default();
        let query: Vec<u16> = xpath.encode_utf16().collect();
        let limits = Limits::IMAGE;
        let Ok(statement) = Converter::new(&settings, limits, &mut arena, Spent::default())
            .convert_to_statement(&query)
        else {
            return;
        };
        let Ok(optimised) = super::optimise(statement, &settings, limits, &mut arena) else {
            return;
        };
        if let Ok(text) = optimised.text(&arena) {
            assert_eq!(optimised.units, text.len(), "{xpath}");
        }
    }

    /// What `AbstractQueryTest` prints for a conversion: the SQL-2, or
    /// `invalid: ` and a `ParseException`'s message, or `error: ` and
    /// another exception.
    fn got(xpath: &str) -> String {
        match convert(xpath, &Settings::IMAGE) {
            Ok(converted) => String::from_utf16(&converted).expect("vectors are text"),
            Err(error) if error.refusal.is_none() && error.java_class == PARSE_EXCEPTION => {
                format!("invalid: {}", error.message.lossy().replace('\n', " "))
            }
            Err(error) => format!("error: {}: {}", error.java_class, error.message.lossy()),
        }
    }

    /// Oak's `xpath.txt` (oak-core test resources at jackrabbit-oak-1.90.0,
    /// Apache-2.0), every `xpath2sql` line run as `AbstractQueryTest.test`
    /// runs it: the expected line matches the conversion as printed or
    /// after `formatSQL`.
    #[test]
    fn every_oak_xpath2sql_vector_holds() {
        let fixture = include_str!("../../../../tests/fixtures/query/xpath.txt");
        let lines = logical_lines(fixture);
        let mut lines = lines.iter().map(|line| java_trim(line));
        let mut known = HashSet::new();
        let (mut vectors, mut invalid) = (0, 0);
        let mut failures = Vec::new();
        while let Some(line) = lines.next() {
            let Some(xpath) = line.strip_prefix("xpath2sql") else {
                continue;
            };
            let xpath = java_trim(xpath);
            check_units(xpath);
            let mut got = got(xpath);
            let formatted = format_sql(&got);
            if !known.insert(xpath.to_owned()) {
                "duplicate xpath2sql query".clone_into(&mut got);
            }
            let expected = lines.next().expect("an expected line");
            vectors += 1;
            if expected.starts_with("invalid: ") {
                invalid += 1;
            }
            if expected != got && expected != formatted {
                failures.push(format!(
                    "{xpath}\n  expected: {expected}\n  got:      {formatted}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert_eq!((vectors, invalid), (203, 17));
    }

    /// The SQL-2 text of `xpath`.
    fn sql(xpath: &str) -> String {
        let converted =
            convert(xpath, &Settings::IMAGE).unwrap_or_else(|error| panic!("{xpath}: {error}"));
        String::from_utf16(&converted).expect("text")
    }

    #[test]
    fn order_by_score_descending_alone_is_dropped() {
        assert_eq!(
            sql("//*[@a = 1] order by @jcr:score descending"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a where [a] = 1 \
             /* xpath: //*[@a = 1] order by @jcr:score descending */"
        );
        assert!(sql("//*[@a = 1] order by @jcr:score").contains(" order by [jcr:score] /*"));
        assert!(
            sql("//*[@a = 1] order by @jcr:score descending, @b")
                .contains(" order by [jcr:score] desc, [b] /*")
        );
        // without a where clause too
        assert_eq!(
            sql("//* order by @jcr:score descending"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a \
             /* xpath: //* order by @jcr:score descending */"
        );
    }

    #[test]
    fn the_node_type_comes_from_the_first_primary_type_equality() {
        assert_eq!(
            sql("//*[@x = 1 and @jcr:primaryType = 'a' and @jcr:primaryType = 'b']"),
            "select [jcr:path], [jcr:score], * from [a] as a where [x] = 1 \
             and [jcr:primaryType] = 'a' and [jcr:primaryType] = 'b' \
             /* xpath: //*[@x = 1 and @jcr:primaryType = 'a' and @jcr:primaryType = 'b'] */"
        );
        // an explicit type other than nt:base is kept
        assert!(
            sql("//element(*, nt:file)[@jcr:primaryType = 'a']").contains(" from [nt:file] as a ")
        );
        assert!(sql("//element(*, nt:base)[@jcr:primaryType = 'a']").contains(" from [a] as a "));
        // the raw text, whatever the literal
        assert!(sql("//*[@jcr:primaryType = $t]").contains(" from [t] as a "));
        assert!(sql("//*[@jcr:primaryType = 'it''s']").contains(" from [it's] as a "));
        // not under an or, nor for another operator
        assert!(sql("//*[@jcr:primaryType > 'a']").contains(" from [nt:base] as a "));
    }

    #[test]
    fn several_selectors_take_their_own_node_types() {
        let converted = sql("//x[@jcr:primaryType = 'p']/y[@jcr:primaryType = 'q']");
        assert!(
            converted.contains(" from [p] as a inner join [q] as b "),
            "{converted}"
        );
    }

    #[test]
    fn ors_split_into_unions() {
        assert_eq!(
            sql("//*[@x = 1 or @x = 2 or @y = 3]"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a where [x] in(1, 2) \
             union select [jcr:path], [jcr:score], * from [nt:base] as a where [y] = 3 \
             /* xpath: //*[@x = 1 or @x = 2 or @y = 3] */"
        );
        // the first or moves right; the other terms stay in order
        assert_eq!(
            sql("//*[(@a = 1 or @b = 1) and @c = 1 and (@d = 1 or @e = 1)]"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a where [c] = 1 and [a] = 1 \
             and [d] = 1 union select [jcr:path], [jcr:score], * from [nt:base] as a \
             where [c] = 1 and [a] = 1 and [e] = 1 \
             union select [jcr:path], [jcr:score], * from [nt:base] as a \
             where [c] = 1 and [b] = 1 and [d] = 1 \
             union select [jcr:path], [jcr:score], * from [nt:base] as a \
             where [c] = 1 and [b] = 1 and [e] = 1 \
             /* xpath: //*[(@a = 1 or @b = 1) and @c = 1 and (@d = 1 or @e = 1)] */"
        );
    }

    #[test]
    fn a_union_carries_the_order_options_flags_and_comment() {
        assert_eq!(
            sql("explain measure //*[@a = 1 or @b = 2] order by @c option(traversal ok)"),
            "explain measure select [jcr:path], [jcr:score], * from [nt:base] as a \
             where [a] = 1 union select [jcr:path], [jcr:score], * from [nt:base] as a \
             where [b] = 2 order by [c] option(traversal OK) \
             /* xpath: //*[@a = 1 or @b = 2] order by @c option(traversal ok) */"
        );
        // a path union drops its own order by score descending
        assert!(
            sql("/jcr:root/(a | b)//*[@x = 1] order by @jcr:score descending")
                .ends_with(" order by @jcr:score descending */")
        );
        assert!(
            sql("/jcr:root/(a | b)//*[@x = 1] order by @jcr:score")
                .ends_with(" order by @jcr:score */ order by [jcr:score]")
        );
    }

    #[test]
    fn primary_type_ors_split_per_node_type() {
        assert_eq!(
            sql("//*[@jcr:primaryType = 'a' or @jcr:primaryType = 'b']"),
            "select [jcr:path], [jcr:score], * from [a] as a where [jcr:primaryType] = 'a' \
             union select [jcr:path], [jcr:score], * from [b] as a \
             where [jcr:primaryType] = 'b' \
             /* xpath: //*[@jcr:primaryType = 'a' or @jcr:primaryType = 'b'] */"
        );
    }

    /// `//*[@p0 = 1 or @p1 = 1 or …]` with `n` terms.
    fn or_chain(n: usize) -> String {
        let terms: Vec<String> = (0..n).map(|i| format!("@p{i} = 1")).collect();
        format!("//*[{}]", terms.join(" or "))
    }

    #[test]
    fn past_max_union_members_the_statement_stays_whole() {
        // `MAX_UNION` lies past the image's tree bound (`TREE_DEPTH_LIMIT`):
        // these trees are checked under a wider one.
        let wide = Limits {
            condition_depth: 2000,
            union_statements: 2000,
            ..Limits::IMAGE
        };
        let selects = |xpath: &str| {
            let converted = convert_with(xpath, &Settings::IMAGE, wide).expect("converts");
            String::from_utf16(&converted)
                .expect("text")
                .matches("select ")
                .count()
        };
        assert_eq!(selects(&or_chain(1001)), 1001);
        assert_eq!(selects(&or_chain(1002)), 1);
        // 2^10 members pass the bound
        let ors: Vec<String> = (0..10)
            .map(|i| format!("(@a{i} = 1 or @b{i} = 1)"))
            .collect();
        assert_eq!(selects(&format!("//*[{}]", ors.join(" and "))), 1);
        let ors: Vec<String> = (0..9)
            .map(|i| format!("(@a{i} = 1 or @b{i} = 1)"))
            .collect();
        assert_eq!(selects(&format!("//*[{}]", ors.join(" and "))), 512);
        // Under `Limits::IMAGE` (`UNION_STATEMENTS_LIMIT = 1024`),
        // `or_chain(1001)` and `pairs(9)` (512) convert cleanly, while
        // `or_chain(1002)` and `pairs(10)` stay whole past `max_union`.
        let pairs = |count: usize| {
            let ors: Vec<String> = (0..count)
                .map(|i| format!("(@a{i} = 1 or @b{i} = 1)"))
                .collect();
            format!("//*[{}]", ors.join(" and "))
        };
        assert_eq!(
            String::from_utf16(&convert(&or_chain(1001), &Settings::IMAGE).expect("converts"))
                .expect("text")
                .matches("select ")
                .count(),
            1001
        );
        assert_eq!(
            String::from_utf16(&convert(&pairs(9), &Settings::IMAGE).expect("converts"))
                .expect("text")
                .matches("select ")
                .count(),
            512
        );
        // Combining a path union with an OR split past
        // `UNION_STATEMENTS_LIMIT` (2 * 513 = 1026 statements) is refused.
        let half_split: Vec<String> = (0..513).map(|i| format!("@p{i} = 1")).collect();
        let combined = format!("/jcr:root/(a|b)/*[{}]", half_split.join(" or "));
        let refused = convert(&combined, &Settings::IMAGE).expect_err("refused");
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    /// The refusal `convert_with` raises.
    fn refusal(xpath: &str, limits: Limits) -> QueryError {
        convert_with(xpath, &Settings::IMAGE, limits).expect_err("refused")
    }

    #[test]
    fn trees_the_split_builds_are_depth_bounded() {
        let limits = Limits {
            condition_depth: 40,
            union_statements: 40,
            ..Limits::IMAGE
        };
        // two chains of 30 within the bound, flattened into one of 60
        let a: Vec<String> = (0..30).map(|i| format!("@a{i} = 1")).collect();
        let b: Vec<String> = (0..30).map(|i| format!("@b{i} = 1")).collect();
        let xpath = format!(
            "//*[({}) and ({}) and (@x = 1 or @y = 1)]",
            a.join(" and "),
            b.join(" and ")
        );
        let error = refusal(&xpath, limits);
        assert_eq!(error.refusal, Some("R-query-stack-depth"), "{error}");
        // without an or the flattened chain is never used
        let xpath = format!("//*[({}) and ({})]", a.join(" and "), b.join(" and "));
        assert!(convert_with(&xpath, &Settings::IMAGE, limits).is_ok());
        // a union of more members than the bound
        let error = refusal(&or_chain(50), limits);
        assert_eq!(error.refusal, Some("R-query-stack-depth"), "{error}");
    }

    #[test]
    fn the_split_text_is_size_bounded() {
        let plain = convert(&or_chain(3), &Settings::IMAGE).expect("converts");
        let limits = Limits {
            converted_units: plain.len() - 1,
            ..Limits::IMAGE
        };
        assert_eq!(refusal(&or_chain(3), limits).refusal, Some("R-query-heap"));
    }

    #[test]
    fn multi_branch_unions_exceeding_limit_fail_promptly() {
        let small = Limits {
            union_statements: 16,
            ..Limits::IMAGE
        };
        assert_eq!(
            refusal(&or_chain(1001), small).refusal,
            Some("R-query-stack-depth")
        );

        let branches: Vec<String> = (0..64).map(|i| format!("b{i}")).collect();
        let ors: Vec<String> = (0..200).map(|i| format!("@p{i} = 1")).collect();
        let multi_branch = format!("/jcr:root/({})/*[{}]", branches.join("|"), ors.join(" or "));
        assert_eq!(
            refusal(&multi_branch, Limits::IMAGE).refusal,
            Some("R-query-stack-depth")
        );
    }

    #[test]
    fn or_branches_anded_with_deep_and_chain_optimize_linearly() {
        let ors: Vec<String> = (0..505).map(|i| format!("@o{i} = 1")).collect();
        let ands: Vec<String> = (0..150).map(|i| format!("@a{i} = 1")).collect();
        let xpath = format!("//*[({}) and ({})]", ors.join(" or "), ands.join(" and "));
        let started = std::time::Instant::now();
        let converted = convert(&xpath, &Settings::IMAGE).expect("converts");
        let elapsed = started.elapsed();
        assert!(
            elapsed.as_secs_f64() < 5.0,
            "505-OR x 150-AND conversion took {elapsed:?}"
        );
        let sql = String::from_utf16(&converted).expect("utf16");
        assert_eq!(sql.matches("select ").count(), 505);
    }
}
