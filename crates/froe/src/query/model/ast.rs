//! The statement as Oak's SQL-2 parser builds it: `oak-core` `query/ast/`
//! (`QueryImpl`, `UnionQueryImpl` and the `*Impl` nodes of
//! `AstElementFactory`), and the full-text expression of `oak-query-spi`
//! `spi/query/fulltext/` (QL §4, §8.2). SQL (JCR 1.0) and `XPath` reach the
//! same tree (QL §6, §7).
//!
//! Plain data: the parsers build it, `render-the-ast-text` (task 1320) adds
//! every node's `toString` (QL §9) and Oak's `hashCode`/`equals`, and the
//! engine normalises and evaluates it. Names are as the parser read them
//! (QL §4.12) until `init` maps them to their Oak form (QL §10.1, §11.1).
//!
//! **UTF-16.** A statement given to froe is Rust text, so it holds no
//! unpaired surrogate; one reaches the tree only through an `XPath` name
//! escape (`_xD800_`, which `ISO9075.decode` turns into a lone half and the
//! converted SQL-2 text carries), a bound value, or `FullTextParser`'s
//! boost eating the high half of a pair. So the names, paths and texts
//! those can feed are [`JavaText`]: property and column names, the
//! full-text property and path, the path constraints' paths, the full-text
//! terms and the statement text. Selector names, node-type names, bind
//! variable names, the native language and the options are read only from
//! the statement's own text (the converter names its selectors `a`, `b`, …
//! and copies node types and options undecoded), so they stay `String`
//! (UTF-16 follow-up 2, `tests/fixtures/query-utf16-names/`).
//!
//! The derived `PartialEq` is structural, for tests. Oak's equality is
//! textual for most nodes (below) and is what `JavaHashed` implements; the
//! simplifications and unions use that one.

use crate::java_hash::GenericJavaHashSet;

use super::values::{JavaText, PropertyType, PropertyValue};

mod text;

pub(crate) use text::JavaString;

#[cfg(test)]
pub(crate) use text::work;

/// A parsed statement: one query, or a union of two (QL §4.1).
#[expect(
    clippy::large_enum_variant,
    reason = "the frozen interface (ARCHITECTURE § Interfaces) keeps the query unboxed"
)]
#[derive(Debug, Clone)]
pub(crate) enum Statement {
    /// `QueryImpl`.
    Query(Query),
    /// `UnionQueryImpl`, left-deep for `a UNION b UNION c`.
    Union(Box<Union>),
}

/// `QueryImpl`: one `SELECT` (QL §4.1–§4.11).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `QueryImpl`'s flags one to one"
)]
#[derive(Debug, Clone)]
pub(crate) struct Query {
    /// The columns, wildcards resolved (QL §4.2, §4.3).
    pub(crate) columns: Vec<Column>,
    /// The `FROM` source.
    pub(crate) source: Source,
    /// The `WHERE` constraint.
    pub(crate) constraint: Option<Constraint>,
    /// `ORDER BY`, given to the whole statement (QL §4.1); empty without
    /// one.
    pub(crate) orderings: Vec<Ordering>,
    /// `SELECT DISTINCT`.
    pub(crate) distinct: bool,
    /// `EXPLAIN` (QL §12.5).
    pub(crate) explain: bool,
    /// `MEASURE` (QL §12.5).
    pub(crate) measure: bool,
    /// `isInternal`: the statement contains
    /// `QueryEngine.INTERNAL_SQL2_QUERY` (QL §4.1), so no alternative is
    /// built (QE §2.1 step 5).
    pub(crate) internal: bool,
    /// `OPTION(…)` over the automatic defaults (QL §4.10).
    pub(crate) options: QueryOptions,
    /// `getStatement()`: the text as given, or the text a conversion
    /// composed (`recomposeStatement`, QE §2.2). Java text: the SQL-2
    /// text an `XPath` conversion composed can hold a lone surrogate.
    pub(crate) statement: JavaText,
    /// `setLimit`: `OPTION(LIMIT n)` or the caller's (QL §1.2 step 6).
    pub(crate) limit: Option<i64>,
    /// `setOffset`: `OPTION(OFFSET n)` or the caller's.
    pub(crate) offset: Option<i64>,
}

/// `UnionQueryImpl`: `left UNION [ALL] right` (QL §4.1, §12.4; QE §7.5,
/// §7.6).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `UnionQueryImpl`'s flags one to one"
)]
#[derive(Debug, Clone)]
pub(crate) struct Union {
    /// The left statement.
    pub(crate) left: Statement,
    /// The right statement.
    pub(crate) right: Statement,
    /// `UNION ALL` (`unionAll`): rows are not de-duplicated.
    pub(crate) all: bool,
    /// `ORDER BY` of the whole union; each side gets its own copy
    /// (`UnionQueryImpl.setOrderings`, QE §2.2).
    pub(crate) orderings: Vec<Ordering>,
    /// `EXPLAIN`.
    pub(crate) explain: bool,
    /// `MEASURE`.
    pub(crate) measure: bool,
    /// `isInternal`.
    pub(crate) internal: bool,
    /// `setLimit`.
    pub(crate) limit: Option<i64>,
    /// `setOffset`.
    pub(crate) offset: Option<i64>,
}

/// `QueryOptions` (QL §4.10); the `OPTION` clause of a union is given to
/// both sides.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct QueryOptions {
    /// `traversal`.
    pub(crate) traversal: Traversal,
    /// `indexName`: `OPTION(INDEX NAME x)`.
    pub(crate) index_name: Option<String>,
    /// `indexTag`: `OPTION(INDEX TAG x)`.
    pub(crate) index_tag: Option<String>,
    /// `limit`: set only by an automatic-options mapping (none in the
    /// image).
    pub(crate) limit: Option<i64>,
    /// `offset`: likewise.
    pub(crate) offset: Option<i64>,
    /// `prefetch`: `OPTION(PREFETCH ('a', …))`.
    pub(crate) prefetch: Vec<String>,
    /// `prefetchCount`: `OPTION(PREFETCHES n)`, cast to `int`.
    pub(crate) prefetch_count: Option<i32>,
}

/// `QueryOptions.Traversal`, in declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Traversal {
    /// `OK`: a potentially slow traversal neither fails nor warns.
    Ok,
    /// `WARN`: it is logged.
    Warn,
    /// `FAIL`: it fails the query (QE §5.5).
    Fail,
    /// `DEFAULT`: `FAIL` if `failTraversal`, else `WARN`.
    #[default]
    Default,
}

/// `ColumnImpl` / `FacetColumnImpl` (QL §4.2, §4.3).
#[expect(
    clippy::struct_field_names,
    reason = "the fields keep the names of `ColumnImpl`'s getters"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Column {
    /// The selector the column reads.
    pub(crate) selector_name: String,
    /// The property (or pseudo-property such as `jcr:path`, `rep:excerpt`)
    /// it reads.
    pub(crate) property_name: JavaText,
    /// `getColumnName()`.
    pub(crate) column_name: JavaText,
    /// A `FacetColumnImpl`: the property name starts with `rep:facet`.
    pub(crate) facet: bool,
}

/// `OrderingImpl`: an operand and its direction (`Order`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ordering {
    /// The operand ordered by.
    pub(crate) operand: DynamicOperand,
    /// `Order.DESCENDING`.
    pub(crate) descending: bool,
}

/// `SourceImpl`: a selector or a join.
#[expect(
    clippy::large_enum_variant,
    reason = "the frozen interface (ARCHITECTURE § Interfaces) keeps the selector unboxed"
)]
#[derive(Debug, Clone)]
pub(crate) enum Source {
    /// `SelectorImpl`.
    Selector(Selector),
    /// `JoinImpl`, left-deep.
    Join(Box<Join>),
}

/// `SelectorImpl` as built from its node type (QL §4.4, QE §4.1).
#[expect(
    clippy::struct_field_names,
    reason = "the fields keep the names of `SelectorImpl`'s getters"
)]
#[derive(Debug, Clone)]
pub(crate) struct Selector {
    /// The Oak node-type name as written (`FROM [nt:base]`).
    pub(crate) node_type: String,
    /// The type node's `jcr:nodeTypeName` (`getNodeType()`); `None` is
    /// Oak's `null`, for a type node without a single `NAME` one
    /// ([`SelectorTypeSets`](crate::query::indexes::type_registry::SelectorTypeSets)).
    pub(crate) node_type_name: Option<String>,
    /// The selector name; the Oak node-type name when no `AS` is given.
    pub(crate) selector_name: String,
    /// `nt:base`: every node matches and the three sets are empty.
    pub(crate) matches_all_types: bool,
    /// The type's `isMixin()`: which set holds a `null` name.
    pub(crate) is_mixin: bool,
    /// `rep:supertypes` and the type itself, as a `HashSet` built in
    /// stored order (QE §4.1).
    pub(crate) supertypes: GenericJavaHashSet<String>,
    /// `rep:primarySubtypes`, and the type itself unless it is a mixin.
    pub(crate) primary_types: GenericJavaHashSet<String>,
    /// `rep:mixinSubtypes`, and the type itself if it is a mixin.
    pub(crate) mixin_types: GenericJavaHashSet<String>,
}

/// `JoinImpl` (QL §4.5, QE §8).
#[expect(
    clippy::struct_field_names,
    reason = "the fields keep the names of `JoinImpl`'s getters"
)]
#[derive(Debug, Clone)]
pub(crate) struct Join {
    /// The left source.
    pub(crate) left: Source,
    /// The right source.
    pub(crate) right: Source,
    /// The join type as written; `applyJoinConditions` turns a right outer
    /// join into a left outer one with the sides swapped.
    pub(crate) join_type: JoinType,
    /// The `ON` condition.
    pub(crate) condition: JoinCondition,
}

/// `JoinType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JoinType {
    /// `INNER JOIN`.
    Inner,
    /// `LEFT OUTER JOIN`.
    LeftOuter,
    /// `RIGHT OUTER JOIN`.
    RightOuter,
}

/// `JoinConditionImpl` (QL §4.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JoinCondition {
    /// `EquiJoinConditionImpl`: `s1.p1 = s2.p2`.
    Equi {
        /// `selector1Name`.
        selector1: String,
        /// `property1Name`.
        property1: String,
        /// `selector2Name`.
        selector2: String,
        /// `property2Name`.
        property2: String,
    },
    /// `SameNodeJoinConditionImpl`: `ISSAMENODE(s1, s2[, path])`.
    SameNode {
        /// `selector1Name`.
        selector1: String,
        /// `selector2Name`.
        selector2: String,
        /// `selector2Path`; the parser supplies `.` when none is written.
        selector2_path: String,
    },
    /// `ChildNodeJoinConditionImpl`: `ISCHILDNODE(child, parent)`.
    ChildNode {
        /// `childSelectorName`.
        child: String,
        /// `parentSelectorName`.
        parent: String,
    },
    /// `DescendantNodeJoinConditionImpl`: `ISDESCENDANTNODE(desc, anc)`.
    DescendantNode {
        /// `descendantSelectorName`.
        descendant: String,
        /// `ancestorSelectorName`.
        ancestor: String,
    },
}

/// `ConstraintImpl` and its subclasses (QL §4.6, §4.7).
///
/// The parser builds binary, left-deep `And`/`Or` nodes (two children);
/// `simplify` flattens them (QL §10.2).
///
/// **Oak's `hashCode`/`equals`** (`oak-core` `query/ast/`, 1.90.0), which
/// order `OrImpl.convertToUnion`'s `HashSet` (QE §2.2) and de-duplicate
/// `simplify`'s `LinkedHashSet`s (QL §10.2):
///
/// * `AndImpl`, `OrImpl`: `List.hashCode()` / `List.equals` of the
///   children;
/// * `InImpl`: the hash of `operand1` (its text); equal when `operand1` is
///   equal and the `HashSet`s of `operand2` are equal;
/// * every other constraint (`ConstraintImpl`): `toString().hashCode()`,
///   equal when the texts are equal.
///
/// `ConstraintImpl` is not `Comparable`: keys of equal hash in a tree slot
/// order by JVM identity hash. That tie (nine or more keys in one slot of
/// a table of at least 64, some of equal hash) has no fixed Oak order;
/// froe produces `java_hash`'s one order and does not refuse (plan 0013
/// STATUS, identity-hash ties). `render-the-ast-text` (1320) implements
/// `JavaHashed` from the text it renders.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Constraint {
    /// `AndImpl`.
    And(Vec<Constraint>),
    /// `OrImpl`.
    Or(Vec<Constraint>),
    /// `NotImpl`.
    Not(Box<Constraint>),
    /// `ComparisonImpl`: `operand1 <operator> operand2`.
    Comparison {
        /// The row's operand.
        operand1: DynamicOperand,
        /// The operator.
        operator: Operator,
        /// The static operand.
        operand2: StaticOperand,
    },
    /// `InImpl`: `operand1 IN (operand2…)`.
    In {
        /// The row's operand.
        operand1: DynamicOperand,
        /// The values, in list order (after `simplify`, `HashSet` order,
        /// QL §10.2).
        operand2: Vec<StaticOperand>,
    },
    /// `PropertyExistenceImpl`: `[s].[p] IS NOT NULL`.
    PropertyExistence {
        /// The selector.
        selector_name: String,
        /// The property.
        property_name: JavaText,
    },
    /// `PropertyInexistenceImpl`: `[s].[p] IS NULL`.
    PropertyInexistence {
        /// The selector.
        selector_name: String,
        /// The property.
        property_name: JavaText,
    },
    /// `FullTextSearchImpl`, or `NotFullTextSearchImpl` when `negated`
    /// (QL §4.7, §10.2).
    FullTextSearch {
        /// The selector.
        selector_name: String,
        /// The part of the property argument before its last `/`.
        relative_path: Option<JavaText>,
        /// The property after the last `/`; `None` for `*` (every
        /// property).
        property_name: Option<JavaText>,
        /// The full-text expression, parsed from its string value when the
        /// filter is built (QL §8.1).
        expression: StaticOperand,
        /// `NotFullTextSearchImpl`: the negation `simplify` builds.
        negated: bool,
    },
    /// `SameNodeImpl`: `ISSAMENODE([s,] path)`.
    SameNode {
        /// The selector.
        selector_name: String,
        /// The path as written.
        path: JavaText,
    },
    /// `ChildNodeImpl`: `ISCHILDNODE([s,] path)`.
    ChildNode {
        /// The selector.
        selector_name: String,
        /// The parent path as written.
        path: JavaText,
    },
    /// `DescendantNodeImpl`: `ISDESCENDANTNODE([s,] path)`.
    DescendantNode {
        /// The selector.
        selector_name: String,
        /// The ancestor path as written.
        path: JavaText,
    },
    /// `SpellcheckImpl`: `SPELLCHECK([s,] x)`.
    Spellcheck {
        /// The selector.
        selector_name: String,
        /// The term to check.
        expression: StaticOperand,
    },
    /// `SuggestImpl`: `SUGGEST([s,] x)`.
    Suggest {
        /// The selector.
        selector_name: String,
        /// The prefix to complete.
        expression: StaticOperand,
    },
    /// `SimilarImpl`: `SIMILAR(.|*, path)` (QL §4.7).
    Similar {
        /// The selector.
        selector_name: String,
        /// The property; `None` for `.` and `*`.
        property_name: Option<JavaText>,
        /// The path of the node to find similar nodes of.
        path_expression: StaticOperand,
    },
    /// `NativeFunctionImpl`: `NATIVE([s,] 'lang', x)`.
    Native {
        /// The selector.
        selector_name: String,
        /// The native language (`lucene`, …).
        language: String,
        /// The native query.
        expression: StaticOperand,
    },
}

/// `Operator`, in declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operator {
    /// `=`.
    Equal,
    /// `<>`.
    NotEqual,
    /// `>`.
    GreaterThan,
    /// `>=`.
    GreaterOrEqual,
    /// `<`.
    LessThan,
    /// `<=`.
    LessOrEqual,
    /// `LIKE`.
    Like,
}

/// `DynamicOperandImpl` and its subclasses (QL §4.8).
///
/// **Oak's `hashCode`/`equals`**: `toString().hashCode()` and text
/// equality (`DynamicOperandImpl`). `InImpl` hashes by it and
/// `OrImpl.simplify` keys a `LinkedHashMap` by it (QL §10.2); a
/// `LinkedHashMap` iterates in insertion order, so the hash decides only
/// equality there. Not `Comparable`: the identity-hash tie note of
/// [`Constraint`] applies wherever Oak keeps operands in a `HashMap`.
/// `render-the-ast-text` (1320) implements `JavaHashed` from the text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DynamicOperand {
    /// `PropertyValueImpl`: `[s].[p]`, or `PROPERTY(…, 'type')`.
    PropertyValue {
        /// The selector.
        selector_name: String,
        /// The property name, possibly a relative path (QL §11.4).
        property_name: JavaText,
        /// The type of `PROPERTY(p, 'type')`; `None` for a plain property
        /// and for an unknown type name (`UNDEFINED`).
        property_type: Option<PropertyType>,
    },
    /// `LengthImpl`: `LENGTH(op)`.
    Length(Box<DynamicOperand>),
    /// `NodeNameImpl`: `NAME([s])`; the selector.
    NodeName(String),
    /// `NodeLocalNameImpl`: `LOCALNAME([s])`; the selector.
    NodeLocalName(String),
    /// `PathImpl`: `PATH([s])`; the selector.
    Path(String),
    /// `FullTextSearchScoreImpl`: `SCORE([s])`; the selector.
    Score(String),
    /// `LowerCaseImpl`: `LOWER(op)`.
    LowerCase(Box<DynamicOperand>),
    /// `UpperCaseImpl`: `UPPER(op)`.
    UpperCase(Box<DynamicOperand>),
    /// `CoalesceImpl`: `COALESCE(op1, op2)`.
    Coalesce(Box<DynamicOperand>, Box<DynamicOperand>),
    /// `FirstImpl`: `FIRST(op)`.
    First(Box<DynamicOperand>),
}

/// `StaticOperandImpl` and its subclasses (QL §4.9).
///
/// **Oak's `hashCode`/`equals`**: `LiteralImpl` → its `PropertyValue`'s
/// (`tag ^ internalString.hashCode()`, equal when `compareTo == 0`, see
/// [`super::values`]); `BindVariableValueImpl` → `name.hashCode()`, equal
/// names. `InImpl.simplify` de-duplicates its list through a `HashSet` of
/// them, so the `IN` list's order after simplification is that set's
/// iteration order (QL §10.2). `StaticOperandImpl` is not `Comparable`: the
/// identity-hash tie note of [`Constraint`] applies, and froe's order is
/// `java_hash`'s. `render-the-ast-text` (1320) implements `JavaHashed`
/// over `convert-and-compare-values`' (1319) value hash.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StaticOperand {
    /// `LiteralImpl`.
    Literal(PropertyValue),
    /// `BindVariableValueImpl`: `$name`.
    BindVariable(String),
    /// `CAST(literal AS type)` not yet converted. Oak's parser converts at
    /// once (`ValueConverter.convert`, QL §4.9 step 5) and keeps a
    /// [`StaticOperand::Literal`]; a parser following it produces a cast
    /// only where the conversion must wait.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "matched in production, constructed in tests")
    )]
    Cast {
        /// The literal to convert.
        value: PropertyValue,
        /// The target type; `None` for an unknown type name (`UNDEFINED`),
        /// whose conversion fails.
        target: Option<PropertyType>,
    },
}

/// A parsed full-text expression: `FullTextExpression` and its subclasses
/// (QL §8.2, §8.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FullTextExpression {
    /// `FullTextAnd`: children de-duplicated by text in first-seen order.
    And(Vec<FullTextExpression>),
    /// `FullTextOr`: likewise.
    Or(Vec<FullTextExpression>),
    /// `FullTextTerm`.
    Term {
        /// The property the term is restricted to (`relativePath/name`).
        property: Option<JavaText>,
        /// The text, escapes removed: Java text, since a boost can eat the
        /// high half of a pair and a bound text can hold a lone half.
        text: JavaText,
        /// A `-` prefix: the term must not match.
        not: bool,
        /// A `\` escape occurred: `filteredText` keeps `*`, `?` and `_`
        /// literally (QL §8.3).
        escaped: bool,
        /// `^boost`, kept as written.
        boost: Option<String>,
    },
    /// `FullTextContains`: the expression of a `CONTAINS` on one property,
    /// as `FullTextSearchImpl.getFullTextConstraint` wraps it.
    Contains {
        /// The property (`relativePath/name`), or `None` for every property.
        property: Option<JavaText>,
        /// `rawText`: the expression's text before parsing.
        raw_text: JavaText,
        /// The parsed expression.
        base: Box<FullTextExpression>,
    },
}
