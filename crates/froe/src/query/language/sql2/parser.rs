//! The SQL-2 grammar (QL §4): `SQL2Parser.parse`, `parseSelect`,
//! `parseColumns`, `resolveColumns`, `parseSource`, `parseSelector`,
//! `parseJoinCondition`, `parseConstraint`, `parseAnd`, `parseCondition`,
//! `parseConditionFunctionIf` and `OPTION` of `oak-core`
//! `query/SQL2Parser.java` (Apache Jackrabbit Oak 1.90.0, read at the
//! tag). The operands are in `operands`.
//!
//! The tree is Oak's: binary, left-deep `And`/`Or` nodes and unions, and
//! a left-deep join. Chains and runs of `NOT` are built in a loop, so
//! they cost no recursion here; the parser recursion (parentheses, nested
//! functions and casts) is bounded by `nesting_depth_limit`, and
//! the depth of the trees the engine recurses over by [`CHAIN_DEPTH_LIMIT`]
//! and [`UNION_LIMIT`] (QL §13.5, `R-query-stack-depth`).

use crate::java_hash::JavaHashMap;
use crate::query::language::nesting::{Nesting, Spent};
use crate::query::QueryError;
use crate::query::model::ast::{
    Column, Constraint, DynamicOperand, Join, JoinCondition, JoinType, Operator, Ordering, Query,
    QueryOptions, Selector, Source, Statement, Traversal, Union,
};

use super::lexer::{Lexer, TokenType, text, units};
use super::{Dialect, TypeLookup, set_limit, set_measure, set_offset, set_options, set_orderings};

/// The refusal past a nesting or tree-depth bound.
pub(crate) const STACK_DEPTH: &str = "R-query-stack-depth";

/// The most `UNION`s a statement may chain: 1024 statements (1023
/// unions). Oak builds the chain in a loop and recurses over it later
/// (`init`, `toString`, `prepare`), one frame per union: the image
/// answered 1024 statements cold (`sql2-union:1024`, `xpath-binary:10`)
/// and overflowed at 1500 cold and at 2000 (QL §13.5).
pub(crate) const UNION_LIMIT: usize = 1023;

/// The deepest `AND`/`OR` (and `NOT`) tree, and the longest join chain,
/// the parser accepts, in operators along the deepest path. Oak builds
/// chains in a loop and recurses over them later, once per operator
/// (`simplify`, `convertToUnion`, `hashCode`, `toString`): the image
/// answered a 4000-term `OR` chain, 3999 operators (slowly, QL §13.5), and
/// 8000 `NOT`s; deeper chains were not measured. froe answers up to that
/// measured depth and refuses past it.
pub(super) const CHAIN_DEPTH_LIMIT: usize = 3999;

/// [`NESTING`]'s construct: a parenthesised SQL-2 constraint.
pub(crate) const PARENS: usize = 0;
/// [`NESTING`]'s construct: a function's operand, `CAST(…)` or SQL-1's
/// `TIMESTAMP` (casts and `TIMESTAMP` unmeasured alone, counted as the
/// functions they recurse like).
pub(crate) const FUNCTION: usize = 1;
/// [`NESTING`]'s construct: a parenthesised SQL-1 constraint.
pub(super) const SQL1_PARENS: usize = 2;
/// [`NESTING`]'s construct: a leading `NOT`, which Oak's `parseCondition`
/// recurses on.
pub(crate) const NEGATION_RUN: usize = 3;

/// The parser recursion's bound, per construct: the deepest each nests in
/// the image alone, as a cold JVM's first query (QL §13.5).
pub(crate) const NESTING: Nesting<4> = Nesting::new([2000, 1250, 8000, NOT_DEPTH_LIMIT]);

/// `QueryEngine.INTERNAL_SQL2_QUERY`.
const INTERNAL_SQL2_QUERY: &str = " /* oak-internal */";

/// The deepest run of `NOT`s the parser accepts. Oak recurses once per
/// `NOT` (`parseCondition`) and then over the `NotImpl` chain: the image
/// answered 8000 (QL §13.5); deeper runs were not measured.
pub(super) const NOT_DEPTH_LIMIT: usize = 8000;

/// [`CHAINS`]' construct: an `AND` or `OR` operator.
const OPERATOR: usize = 0;
/// [`CHAINS`]' construct: a `NOT`.
const NEGATION: usize = 1;

/// The trees the engine recurses over: [`CHAIN_DEPTH_LIMIT`] operators or
/// [`NOT_DEPTH_LIMIT`] `NOT`s along the deepest path, a mix sharing the
/// stack.
const CHAINS: Nesting<2> = Nesting::new([CHAIN_DEPTH_LIMIT, NOT_DEPTH_LIMIT]);

/// A constraint and the stack its `AND`/`OR`/`NOT` tree spends along its
/// deepest path ([`CHAINS`]).
pub(super) struct Node {
    pub(super) constraint: Constraint,
    pub(super) depth: Spent,
}

impl Node {
    /// A leaf constraint.
    pub(super) fn leaf(constraint: Constraint) -> Self {
        Self {
            constraint,
            depth: Spent::default(),
        }
    }
}

/// `ColumnOrWildcard`: a column as written, before `resolveColumns`.
#[expect(
    clippy::struct_field_names,
    reason = "the fields keep the names of `ColumnOrWildcard`'s"
)]
#[derive(Default)]
struct ColumnOrWildcard {
    selector_name: Option<String>,
    /// `None` for a wildcard.
    property_name: Option<String>,
    column_name: Option<String>,
}

/// The parser's state (`SQL2Parser`).
pub(super) struct Parser<'a> {
    /// The tokenizer.
    pub(super) lexer: Lexer,
    /// The registry and name mapper.
    pub(super) lookup: &'a dyn TypeLookup,
    /// The dialect.
    pub(super) dialect: Dialect,
    /// `selectors`: selector name → the Oak node-type name it reads, a
    /// `HashMap` for the whole statement (QL §4.1).
    selectors: JavaHashMap<String>,
    /// The stack the enclosing recursive constructs spend.
    depth: Spent,
    /// The parser recursion's bound, per construct ([`NESTING`]).
    nesting: Nesting<4>,
    /// A chain past [`CHAIN_DEPTH_LIMIT`] was cut short.
    too_deep: bool,
    /// The statement chains more than [`UNION_LIMIT`] unions.
    too_many_unions: bool,
}

impl<'a> Parser<'a> {
    /// A parser over `lexer`.
    pub(super) fn new(
        lexer: Lexer,
        lookup: &'a dyn TypeLookup,
        dialect: Dialect,
        nesting: Nesting<4>,
    ) -> Self {
        Self {
            lexer,
            lookup,
            dialect,
            selectors: JavaHashMap::new(),
            depth: Spent::default(),
            nesting,
            too_deep: false,
            too_many_unions: false,
        }
    }

    /// Enters one recursive construct of `kind` ([`PARENS`] or
    /// [`FUNCTION`]); past the stack the bounds allow, the refusal.
    pub(super) fn enter(&mut self, kind: usize) -> Result<(), QueryError> {
        let kind = self.kind(kind);
        let Some(depth) = self.nesting.enter(self.depth, kind) else {
            return Err(QueryError::refused(
                STACK_DEPTH,
                format!(
                    "the statement nests deeper than the stack Oak's parser has in the image \
                     ({} parentheses or {} functions alone)",
                    self.nesting.bound(self.kind(PARENS)),
                    self.nesting.bound(FUNCTION)
                ),
            ));
        };
        self.depth = depth;
        Ok(())
    }

    /// Leaves a recursive construct of `kind`.
    pub(super) fn leave(&mut self, kind: usize) {
        self.depth = self.nesting.leave(self.depth, self.kind(kind));
    }

    /// The construct `kind` is in this dialect: SQL-1's parentheses are
    /// [`SQL1_PARENS`].
    fn kind(&self, kind: usize) -> usize {
        if kind == PARENS && self.dialect == Dialect::Sql1 {
            SQL1_PARENS
        } else {
            kind
        }
    }

    /// `readIf`.
    pub(super) fn read_if(&mut self, token: &'static str) -> Result<bool, QueryError> {
        self.lexer.read_if(token)
    }

    /// `read(String)`.
    pub(super) fn read_expected(&mut self, token: &str) -> Result<(), QueryError> {
        self.lexer.read_expected(token)
    }

    /// `getSyntaxError(expected)`.
    pub(super) fn syntax_error(&self, expected: &str) -> QueryError {
        self.lexer.syntax_error(Some(expected))
    }

    /// `parse(query, false)`.
    pub(super) fn parse(&mut self) -> Result<Statement, QueryError> {
        self.lexer.start_expecting();
        self.lexer.read()?;
        let explain = self.read_if("EXPLAIN")?;
        let measure = self.read_if("MEASURE")?;
        let mut statement = Statement::Query(self.parse_select()?);
        let mut unions = 0_usize;
        while self.read_if("UNION")? {
            let all = self.read_if("ALL")?;
            let right = Statement::Query(self.parse_select()?);
            unions += 1;
            statement = if unions > UNION_LIMIT {
                // Refused once parsed; the chain is not built further.
                self.too_many_unions = true;
                right
            } else {
                Statement::Union(Box::new(Union {
                    left: statement,
                    right,
                    all,
                    orderings: Vec::new(),
                    explain: false,
                    measure: false,
                    internal: false,
                    limit: None,
                    offset: None,
                }))
            };
        }
        let orderings = if self.read_if("ORDER")? {
            self.read_expected("BY")?;
            Some(self.parse_order()?)
        } else {
            None
        };
        // `settings.getAutomaticQueryOptions()` maps nothing in the image
        // (QL §4.10): the defaults, and no automatic limit or offset.
        let mut options = QueryOptions::default();
        if self.read_if("OPTION")? {
            self.parse_options(&mut statement, &mut options)?;
        }
        if !self.lexer.token.is_empty() {
            return Err(self.syntax_error("<end>"));
        }
        set_orderings(&mut statement, orderings.as_deref());
        match &mut statement {
            Statement::Query(query) => query.explain = explain,
            Statement::Union(union) => union.explain = explain,
        }
        set_measure(&mut statement, measure);
        let internal = self
            .lexer
            .statement()
            .windows(INTERNAL_SQL2_QUERY.len())
            .any(|window| window == units(INTERNAL_SQL2_QUERY).as_slice());
        match &mut statement {
            Statement::Query(query) => query.internal = internal,
            Statement::Union(union) => union.internal = internal,
        }
        set_options(&mut statement, &options);
        if self.too_many_unions {
            return Err(QueryError::refused(
                STACK_DEPTH,
                format!(
                    "the statement chains more than {UNION_LIMIT} unions, past the stack Oak has in the image"
                ),
            ));
        }
        if self.too_deep {
            return Err(QueryError::refused(
                STACK_DEPTH,
                format!(
                    "the statement chains more than {CHAIN_DEPTH_LIMIT} conditions or joins, past the depth Oak was measured to answer in the image"
                ),
            ));
        }
        Ok(statement)
    }

    /// The `OPTION(…)` loop (QL §4.10), after `OPTION`.
    fn parse_options(
        &mut self,
        statement: &mut Statement,
        options: &mut QueryOptions,
    ) -> Result<(), QueryError> {
        self.read_expected("(")?;
        loop {
            if self.read_if("TRAVERSAL")? {
                let name = self.read_name_units()?;
                options.traversal = traversal(&name)?;
            } else if self.read_if("INDEX")? {
                if self.read_if("NAME")? {
                    options.index_name = Some(self.read_name()?);
                } else if self.read_if("TAG")? {
                    options.index_tag = Some(self.read_label()?);
                }
            } else if self.read_if("OFFSET")? {
                let offset = self.read_number()?;
                set_offset(statement, offset);
            } else if self.read_if("LIMIT")? {
                let limit = self.read_number()?;
                set_limit(statement, limit);
            } else if self.read_if("PREFETCHES")? {
                // `(int) readNumber()`: Java's narrowing keeps the low bits.
                #[expect(clippy::cast_possible_truncation, reason = "Java's (int) cast")]
                let count = self.read_number()? as i32;
                options.prefetch_count = Some(count);
            } else if self.read_if("PREFETCH")? {
                self.read_expected("(")?;
                let mut list = Vec::new();
                loop {
                    let value = self.read_string()?;
                    // `PREFETCH` paths are only kept, never printed or
                    // looked up by froe.
                    list.push(value_text(&value)?.into_lossy());
                    if !self.read_if(",")? {
                        break;
                    }
                }
                self.read_expected(")")?;
                options.prefetch = list;
            } else {
                break;
            }
            self.read_if(",")?;
        }
        self.read_expected(")")
    }

    /// `parseSelect()`.
    fn parse_select(&mut self) -> Result<Query, QueryError> {
        self.read_expected("SELECT")?;
        let distinct = self.read_if("DISTINCT")?;
        let mut list = self.parse_columns()?;
        if self.dialect == Dialect::Sql1 {
            add_column_if_necessary(&mut list, "jcr:path");
            add_column_if_necessary(&mut list, "jcr:score");
        }
        self.read_expected("FROM")?;
        let source = self.parse_source()?;
        let columns = self.resolve_columns(list)?;
        let constraint = if self.read_if("WHERE")? {
            Some(self.parse_constraint()?.constraint)
        } else {
            None
        };
        Ok(Query {
            columns,
            source,
            constraint,
            orderings: Vec::new(),
            distinct,
            explain: false,
            measure: false,
            internal: false,
            options: QueryOptions::default(),
            statement: text(self.lexer.statement()),
            limit: None,
            offset: None,
        })
    }

    /// `parseSelector()` (QL §4.4).
    fn parse_selector(&mut self) -> Result<Selector, QueryError> {
        let name = self.read_name()?;
        let Some(node_type) = self.lookup.oak_name(&name)? else {
            return Err(self
                .syntax_error(&format!("could not convert node type name {name}"))
                .caused_by(QueryError::new(
                    "javax.jcr.RepositoryException",
                    format!("Invalid jcr name {name}"),
                )));
        };
        if !self.lookup.exists(&node_type)? {
            return Err(self.syntax_error("unknown node type"));
        }
        let selector_name = if self.read_if("AS")? {
            self.read_name()?
        } else {
            node_type.clone()
        };
        let sets = self.lookup.selector_sets(&node_type)?;
        Ok(Selector {
            node_type,
            node_type_name: sets.node_type_name,
            selector_name,
            matches_all_types: sets.matches_all_types,
            supertypes: sets.supertypes,
            primary_types: sets.primary_types,
            mixin_types: sets.mixin_types,
        })
    }

    /// `readNumber()`: `Long.parseLong(readName())`, else `0-9`.
    fn read_number(&mut self) -> Result<i64, QueryError> {
        let label = self.read_name_units()?;
        crate::java_number::parse_long(&label, 10).map_err(|_| self.syntax_error("0-9"))
    }

    /// `readLabel()`: `[a-zA-Z0-9_]*`, non-empty, at most 128 units.
    fn read_label(&mut self) -> Result<String, QueryError> {
        let label = self.read_name_units()?;
        let valid = !label.is_empty()
            && label.len() <= 128
            && label.iter().all(|&unit| {
                u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            });
        if !valid {
            return Err(self.syntax_error("a-z, A-Z, 0-9, _"));
        }
        Ok(text(&label))
    }

    /// `readName()` (QL §4.12).
    pub(super) fn read_name(&mut self) -> Result<String, QueryError> {
        Ok(text(&self.read_name_units()?))
    }

    /// `readName()` as Java text.
    fn read_name_units(&mut self) -> Result<Vec<u16>, QueryError> {
        let name = match self.lexer.token_type {
            TokenType::End => return Err(self.syntax_error("a token")),
            TokenType::Value => match &self.lexer.value {
                Some(value) => value_text(value)?.units().into_owned(),
                None => Vec::new(),
            },
            _ => self.lexer.token.clone(),
        };
        self.lexer.read()?;
        Ok(name)
    }

    /// `readString()`: the current value token, else `string value`.
    pub(super) fn read_string(
        &mut self,
    ) -> Result<crate::query::model::values::PropertyValue, QueryError> {
        if self.lexer.token_type != TokenType::Value {
            return Err(self.syntax_error("string value"));
        }
        let value = self
            .lexer
            .value
            .clone()
            .unwrap_or_else(|| unreachable!("a value token always carries its value"));
        self.lexer.read()?;
        Ok(value)
    }

    /// `parseSource()` (QL §4.5).
    fn parse_source(&mut self) -> Result<Source, QueryError> {
        let selector = self.parse_selector()?;
        self.selectors
            .insert(selector.selector_name.clone(), selector.node_type.clone());
        let mut source = Source::Selector(selector);
        let mut joins = 0_usize;
        loop {
            let join_type = if self.read_if("RIGHT")? {
                self.read_expected("OUTER")?;
                JoinType::RightOuter
            } else if self.read_if("LEFT")? {
                self.read_expected("OUTER")?;
                JoinType::LeftOuter
            } else if self.read_if("INNER")? {
                JoinType::Inner
            } else {
                break;
            };
            self.read_expected("JOIN")?;
            let selector = self.parse_selector()?;
            self.selectors
                .insert(selector.selector_name.clone(), selector.node_type.clone());
            self.read_expected("ON")?;
            let condition = self.parse_join_condition()?;
            joins += 1;
            if joins > CHAIN_DEPTH_LIMIT {
                // Refused once parsed; the chain is not built further.
                self.too_deep = true;
                source = Source::Selector(selector);
            } else {
                source = Source::Join(Box::new(Join {
                    left: source,
                    right: Source::Selector(selector),
                    join_type,
                    condition,
                }));
            }
        }
        Ok(source)
    }

    /// `parseJoinCondition()` (QL §4.5).
    fn parse_join_condition(&mut self) -> Result<JoinCondition, QueryError> {
        let identifier = self.lexer.token_type == TokenType::Identifier;
        let name = self.read_name()?;
        if identifier && self.read_if("(")? {
            let condition = if is_function(&name, "ISSAMENODE") {
                let selector1 = self.read_name()?;
                self.read_expected(",")?;
                let selector2 = self.read_name()?;
                let selector2_path = if self.read_if(",")? {
                    self.read_name()?
                } else {
                    ".".to_owned()
                };
                JoinCondition::SameNode {
                    selector1,
                    selector2,
                    selector2_path,
                }
            } else if is_function(&name, "ISCHILDNODE") {
                let child = self.read_name()?;
                self.read_expected(",")?;
                let parent = self.read_name()?;
                JoinCondition::ChildNode { child, parent }
            } else if is_function(&name, "ISDESCENDANTNODE") {
                let descendant = self.read_name()?;
                self.read_expected(",")?;
                let ancestor = self.read_name()?;
                JoinCondition::DescendantNode {
                    descendant,
                    ancestor,
                }
            } else {
                return Err(self.syntax_error("ISSAMENODE, ISCHILDNODE, or ISDESCENDANTNODE"));
            };
            self.read_expected(")")?;
            return Ok(condition);
        }
        self.read_expected(".")?;
        let property1 = self.read_name()?;
        self.read_expected("=")?;
        let selector2 = self.read_name()?;
        self.read_expected(".")?;
        let property2 = self.read_name()?;
        Ok(JoinCondition::Equi {
            selector1: name,
            property1,
            selector2,
            property2,
        })
    }

    /// `left <operator> right`, left-deep; a tree past
    /// [`CHAIN_DEPTH_LIMIT`] is cut short and refused once parsed.
    fn combine(&mut self, left: Node, right: Node, or: bool) -> Node {
        let Some(depth) = CHAINS.enter(left.depth.max(right.depth), OPERATOR) else {
            self.too_deep = true;
            return right;
        };
        let children = vec![left.constraint, right.constraint];
        Node {
            constraint: if or {
                Constraint::Or(children)
            } else {
                Constraint::And(children)
            },
            depth,
        }
    }

    /// `parseConstraint()`.
    pub(super) fn parse_constraint(&mut self) -> Result<Node, QueryError> {
        let mut node = self.parse_and()?;
        while self.read_if("OR")? {
            let right = self.parse_and()?;
            node = self.combine(node, right, true);
        }
        Ok(node)
    }

    /// `parseAnd()`.
    fn parse_and(&mut self) -> Result<Node, QueryError> {
        let mut node = self.parse_condition()?;
        while self.read_if("AND")? {
            let right = self.parse_condition()?;
            node = self.combine(node, right, false);
        }
        Ok(node)
    }

    /// `parseCondition()` (QL §4.6).
    ///
    /// Oak recurses once per leading `NOT` (`factory.not(parseCondition())`,
    /// a tail call); froe counts them and wraps the condition after them in
    /// as many `Not`s, which the tree-depth bound covers.
    fn parse_condition(&mut self) -> Result<Node, QueryError> {
        let mut nots = 0_usize;
        while self.read_if("NOT")? {
            // Oak's `parseCondition` recursion, one level per `NOT`.
            self.enter(NEGATION_RUN)?;
            nots += 1;
        }
        let parsed = self.parse_unnegated_condition();
        for _ in 0..nots {
            self.leave(NEGATION_RUN);
        }
        let mut node = parsed?;
        for _ in 0..nots {
            node = self.not(node);
        }
        Ok(node)
    }

    /// `parseCondition()` past its leading `NOT`s.
    fn parse_unnegated_condition(&mut self) -> Result<Node, QueryError> {
        if self.read_if("(")? {
            self.enter(PARENS)?;
            let inner = self.parse_constraint()?;
            self.read_expected(")")?;
            self.leave(PARENS);
            return Ok(inner);
        }
        if self.lexer.token_type == TokenType::Identifier {
            let identifier = self.read_name()?;
            if self.read_if("(")? {
                if let Some(constraint) = self.parse_condition_function_if(&identifier)? {
                    return Ok(Node::leaf(constraint));
                }
                let operand = self.parse_expression_function(&identifier)?;
                return self.parse_predicate(operand);
            }
            let (selector_name, property_name) = if self.read_if(".")? {
                (identifier, self.read_name()?)
            } else {
                (self.only_selector_name()?, identifier)
            };
            return self.parse_predicate(DynamicOperand::PropertyValue {
                selector_name,
                property_name,
                property_type: None,
            });
        }
        // Oak's `"[".equals(currentToken)` branch is unreachable: a
        // bracketed token is an identifier, taken above.
        if self.dialect == Dialect::Sql1 {
            // SQL-1: `'v' IN prop` (QL §6).
            let left = self.parse_static_operand()?;
            if self.read_if("IN")? {
                let right = self.parse_dynamic_operand()?;
                return Ok(Node::leaf(Constraint::Comparison {
                    operand1: right,
                    operator: Operator::Equal,
                    operand2: left,
                }));
            }
        }
        Err(self.lexer.syntax_error_list())
    }

    /// `NotImpl(inner)`, one level deeper.
    fn not(&mut self, inner: Node) -> Node {
        let Some(depth) = CHAINS.enter(inner.depth, NEGATION) else {
            self.too_deep = true;
            return inner;
        };
        Node {
            constraint: Constraint::Not(Box::new(inner.constraint)),
            depth,
        }
    }

    /// `parseCondition(left)`: the predicate (QL §4.6).
    fn parse_predicate(&mut self, left: DynamicOperand) -> Result<Node, QueryError> {
        const COMPARISONS: [(&str, Operator); 6] = [
            ("=", Operator::Equal),
            ("<>", Operator::NotEqual),
            ("<", Operator::LessThan),
            (">", Operator::GreaterThan),
            ("<=", Operator::LessOrEqual),
            (">=", Operator::GreaterOrEqual),
        ];
        for (token, operator) in COMPARISONS {
            if self.read_if(token)? {
                let operand2 = self.parse_static_operand()?;
                return Ok(comparison(left, operator, operand2));
            }
        }
        if self.read_if("LIKE")? {
            let operand2 = self.parse_static_operand()?;
            if self.dialect == Dialect::Sql1 && self.read_if("ESCAPE")? {
                self.check_escape()?;
            }
            return Ok(comparison(left, Operator::Like, operand2));
        }
        if self.read_if("IN")? {
            self.read_expected("(")?;
            let mut list = Vec::new();
            loop {
                list.push(self.parse_static_operand()?);
                if !self.read_if(",")? {
                    break;
                }
            }
            self.read_expected(")")?;
            return Ok(Node::leaf(Constraint::In {
                operand1: left,
                operand2: list,
            }));
        }
        if self.read_if("IS")? {
            let not = self.read_if("NOT")?;
            self.read_expected("NULL")?;
            let DynamicOperand::PropertyValue {
                selector_name,
                property_name,
                ..
            } = left
            else {
                return Err(
                    self.syntax_error("propertyName (NOT NULL is only supported for properties)")
                );
            };
            return Ok(Node::leaf(if not {
                Constraint::PropertyExistence {
                    selector_name,
                    property_name,
                }
            } else {
                Constraint::PropertyInexistence {
                    selector_name,
                    property_name,
                }
            }));
        }
        if self.read_if("NOT")? {
            if self.read_if("IS")? {
                self.read_expected("NULL")?;
                let DynamicOperand::PropertyValue {
                    selector_name,
                    property_name,
                    ..
                } = left
                else {
                    return Err(Lexer::parse_exception(format!(
                        "Only property values can be tested for NOT IS NULL; got: {}",
                        class_name(&left)
                    )));
                };
                return Ok(Node::leaf(Constraint::PropertyExistence {
                    selector_name,
                    property_name,
                }));
            }
            self.read_expected("LIKE")?;
            let operand2 = self.parse_static_operand()?;
            let like = comparison(left, Operator::Like, operand2);
            return Ok(self.not(like));
        }
        Err(self.lexer.syntax_error_list())
    }

    /// `getOnlySelectorName()` (QL §4.11).
    pub(super) fn only_selector_name(&self) -> Result<String, QueryError> {
        let mut names = self.selectors.keys();
        let first = names.next();
        if names.next().is_some() {
            return Err(self.syntax_error(
                "Need to specify the selector name because the query contains more than one selector.",
            ));
        }
        // An empty map is unreachable from valid token order (QL §4.11).
        first
            .map(str::to_owned)
            .ok_or_else(|| QueryError::new("java.util.NoSuchElementException", ""))
    }

    /// `parseOrder()`.
    fn parse_order(&mut self) -> Result<Vec<Ordering>, QueryError> {
        let mut orderings = Vec::new();
        loop {
            let operand = self.parse_dynamic_operand()?;
            let descending = if self.read_if("DESC")? {
                true
            } else {
                self.read_if("ASC")?;
                false
            };
            orderings.push(Ordering {
                operand,
                descending,
            });
            if !self.read_if(",")? {
                return Ok(orderings);
            }
        }
    }

    /// `parseColumns()` (QL §4.2).
    fn parse_columns(&mut self) -> Result<Vec<ColumnOrWildcard>, QueryError> {
        if self.read_if("*")? {
            return Ok(vec![ColumnOrWildcard::default()]);
        }
        let mut list = Vec::new();
        loop {
            let mut column = ColumnOrWildcard::default();
            if self.read_if("*")? {
                column.property_name = None;
            } else if self.read_if("EXCERPT")? {
                column.property_name = Some("rep:excerpt".to_owned());
                self.read_expected("(")?;
                if !self.read_if(")")? {
                    if !self.read_if(".")? {
                        column.selector_name = Some(self.read_name()?);
                    }
                    self.read_expected(")")?;
                }
                self.read_optional_alias(&mut column)?;
            } else {
                let name = self.read_name()?;
                if name == "rep:spellcheck" {
                    column.property_name = Some(name);
                    if self.read_if("(")? {
                        self.read_expected(")")?;
                        column.property_name = Some(":spellcheck".to_owned());
                    }
                    self.read_optional_alias(&mut column)?;
                } else if self.read_if(".")? {
                    if self.read_if("*")? {
                        column.selector_name = Some(name);
                    } else {
                        let property = self.read_name()?;
                        let default_name = format!("{name}.{property}");
                        column.selector_name = Some(name);
                        column.property_name = Some(property);
                        if !self.read_optional_alias(&mut column)? {
                            column.column_name = Some(default_name);
                        }
                    }
                } else {
                    column.property_name = Some(name);
                    self.read_optional_alias(&mut column)?;
                }
            }
            list.push(column);
            if !self.read_if(",")? {
                return Ok(list);
            }
        }
    }

    /// `readOptionalAlias(column)`.
    fn read_optional_alias(&mut self, column: &mut ColumnOrWildcard) -> Result<bool, QueryError> {
        if self.read_if("AS")? {
            column.column_name = Some(self.read_name()?);
            return Ok(true);
        }
        Ok(false)
    }

    /// `resolveColumns(list)` (QL §4.2, §4.3).
    fn resolve_columns(&self, list: Vec<ColumnOrWildcard>) -> Result<Vec<Column>, QueryError> {
        let mut columns = Vec::new();
        for column in list {
            match column.property_name {
                None => self.add_wildcard_columns(&mut columns, column.selector_name.as_deref())?,
                Some(property_name) => {
                    let selector_name = match column.selector_name {
                        Some(name) => name,
                        None => self.only_selector_name()?,
                    };
                    let column_name = column.column_name.unwrap_or_else(|| property_name.clone());
                    columns.push(make_column(selector_name, property_name, column_name));
                }
            }
        }
        Ok(columns)
    }

    /// `addWildcardColumns(columns, selectorName)`.
    fn add_wildcard_columns(
        &self,
        columns: &mut Vec<Column>,
        selector_name: Option<&str>,
    ) -> Result<(), QueryError> {
        match selector_name {
            None => {
                for (name, node_type) in self.selectors.iter() {
                    self.add_selector_wildcard_columns(columns, name, node_type)?;
                }
                Ok(())
            }
            Some(name) => match self.selectors.get(name) {
                Some(node_type) => self.add_selector_wildcard_columns(columns, name, node_type),
                None => Err(self.syntax_error(&format!("Unknown selector: {name}"))),
            },
        }
    }

    /// `addWildcardColumns(columns, selector)`: the selector's
    /// single-valued property names, then OAK-1354's selector-named column
    /// if the list is still empty.
    fn add_selector_wildcard_columns(
        &self,
        columns: &mut Vec<Column>,
        selector_name: &str,
        node_type: &str,
    ) -> Result<(), QueryError> {
        for property_name in self.lookup.wildcard_columns(node_type)? {
            let property_name = jcr_name(property_name)?;
            let column_name = if self.dialect == Dialect::XPath {
                property_name.clone()
            } else {
                format!("{selector_name}.{property_name}")
            };
            columns.push(make_column(
                selector_name.to_owned(),
                property_name,
                column_name,
            ));
        }
        if columns.is_empty() {
            columns.push(make_column(
                selector_name.to_owned(),
                selector_name.to_owned(),
                selector_name.to_owned(),
            ));
        }
        Ok(())
    }

    /// SQL-1's `LIKE … ESCAPE e`: only the literal `'\'` (QL §6).
    fn check_escape(&mut self) -> Result<(), QueryError> {
        let escape = self.parse_static_operand()?;
        let accepted = match &escape {
            crate::query::model::ast::StaticOperand::Literal(value) => value_text(value)? == "\\",
            _ => false,
        };
        if accepted {
            Ok(())
        } else {
            // Oak's Java literal is `"only ESCAPE '\' is supported"`, where
            // `\'` is a quote: the text has no backslash.
            Err(self.syntax_error("only ESCAPE '' is supported"))
        }
    }
}

/// `ComparisonImpl(left, operator, right)`.
fn comparison(
    operand1: DynamicOperand,
    operator: Operator,
    operand2: crate::query::model::ast::StaticOperand,
) -> Node {
    Node::leaf(Constraint::Comparison {
        operand1,
        operator,
        operand2,
    })
}

/// `AstElementFactory.column`: a `FacetColumnImpl` for a `rep:facet…`
/// property.
fn make_column(selector_name: String, property_name: String, column_name: String) -> Column {
    Column {
        facet: property_name.starts_with("rep:facet"),
        selector_name,
        property_name,
        column_name,
    }
}

/// `addColumnIfNecessary(list, name, name)` (SQL-1, QL §6).
fn add_column_if_necessary(list: &mut Vec<ColumnOrWildcard>, name: &str) {
    if list
        .iter()
        .any(|column| column.column_name.as_deref() == Some(name))
    {
        return;
    }
    list.push(ColumnOrWildcard {
        selector_name: None,
        property_name: Some(name.to_owned()),
        column_name: Some(name.to_owned()),
    });
}

/// `namePathMapper.getJcrName(oakName)` without session remappings: the
/// name itself, after `checkArgument` refuses a hidden (`:…`) or expanded
/// (`{ns}…`) name with an `IllegalArgumentException` whose message is the
/// name.
fn jcr_name(name: String) -> Result<String, QueryError> {
    let expanded = name.strip_prefix('{').is_some_and(|rest| {
        rest.find('}').is_some_and(|brace| {
            let namespace = &rest[..brace];
            namespace.is_empty() || namespace == "internal" || namespace.contains(':')
        })
    });
    if name.starts_with(':') || expanded {
        return Err(QueryError::new("java.lang.IllegalArgumentException", name));
    }
    Ok(name)
}

/// `getValue(Type.STRING)` of a literal.
pub(super) fn value_text(
    value: &crate::query::model::values::PropertyValue,
) -> Result<crate::query::model::values::JavaText, QueryError> {
    use crate::query::model::values::conversion::{NO_STORE, text};
    let Some(first) = value.values.first() else {
        return Ok(crate::query::model::values::JavaText::new());
    };
    text(first, NO_STORE)
        .map_err(crate::query::model::values::conversion::ValueError::into_query_error)
}

/// `name.equalsIgnoreCase(function)`.
pub(super) fn is_function(name: &str, function: &str) -> bool {
    crate::java::equals_ignore_case(name, function)
}

/// `Traversal.valueOf(name.toUpperCase(Locale.ENGLISH))`; any other name
/// is `IllegalArgumentException("No enum constant …")` (QL §4.10).
fn traversal(name: &[u16]) -> Result<Traversal, QueryError> {
    let upper = text(&super::operands::to_upper_case_english(name));
    match upper.as_str() {
        "OK" => Ok(Traversal::Ok),
        "WARN" => Ok(Traversal::Warn),
        "FAIL" => Ok(Traversal::Fail),
        "DEFAULT" => Ok(Traversal::Default),
        _ => Err(QueryError::new(
            "java.lang.IllegalArgumentException",
            format!(
                "No enum constant org.apache.jackrabbit.oak.query.QueryOptions.Traversal.{upper}"
            ),
        )),
    }
}

/// The class `left.getClass().getName()` names.
fn class_name(operand: &DynamicOperand) -> &'static str {
    match operand {
        DynamicOperand::PropertyValue { .. } => {
            "org.apache.jackrabbit.oak.query.ast.PropertyValueImpl"
        }
        DynamicOperand::Length(_) => "org.apache.jackrabbit.oak.query.ast.LengthImpl",
        DynamicOperand::NodeName(_) => "org.apache.jackrabbit.oak.query.ast.NodeNameImpl",
        DynamicOperand::NodeLocalName(_) => "org.apache.jackrabbit.oak.query.ast.NodeLocalNameImpl",
        DynamicOperand::Path(_) => "org.apache.jackrabbit.oak.query.ast.PathImpl",
        DynamicOperand::Score(_) => "org.apache.jackrabbit.oak.query.ast.FullTextSearchScoreImpl",
        DynamicOperand::LowerCase(_) => "org.apache.jackrabbit.oak.query.ast.LowerCaseImpl",
        DynamicOperand::UpperCase(_) => "org.apache.jackrabbit.oak.query.ast.UpperCaseImpl",
        DynamicOperand::Coalesce(..) => "org.apache.jackrabbit.oak.query.ast.CoalesceImpl",
        DynamicOperand::First(_) => "org.apache.jackrabbit.oak.query.ast.FirstImpl",
    }
}
