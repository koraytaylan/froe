//! Normalisation of a parsed statement: `QueryImpl.init` with its
//! `simplify`, and the alternative query that converts `OR` to `UNION`
//! (`buildAlternativeQuery`, [`union_conversion`]).
//!
//! QL §10.1, §10.2, §10.4 and QE §2.2, §3.1 specify it. The port is
//! `oak-core` `query/QueryImpl.java` (`init`, `buildAlternativeQuery`,
//! `recomposeStatement`, `copyOf`), `UnionQueryImpl.java` and the
//! `query/ast/` classes `AndImpl`, `OrImpl`, `NotImpl`, `InImpl`,
//! `FullTextSearchImpl`, `NotFullTextSearchImpl`, `AstElement`
//! (`normalizePropertyName`, `normalizePath`) and `AstVisitorBase`
//! (Apache Jackrabbit Oak 1.90.0, read at the tag).
//!
//! **Order.** `QueryEngineImpl.parseQuery` builds the alternative from the
//! parsed, un-initialised tree, then initialises both queries (QL §1.2
//! steps 4–5): [`alternative`] before [`init`], so the conversion sees the
//! tree before `simplify`.
//!
//! **Depth.** The parser builds `AND`/`OR` chains left-deep and lets them
//! reach 3999 operators (QL §13.5); `simplify`, the conversion and the AST
//! texts recurse over them, so both entry points run on a thread whose
//! stack fits that depth ([`STACK_SIZE`]). Oak's super-linear steps are not
//! repeated where the result does not depend on them: `simplify` grows
//! each level's `LinkedHashSet` from the one below instead of copying it
//! (the copy keeps insertion order, so the result is the same), and every
//! constraint's hash is computed once.

#![allow(
    dead_code,
    reason = "the driver of run-the-engine (1338) calls the alternative and init"
)]

mod union_conversion;

#[allow(
    unused_imports,
    reason = "the entry point the driver of run-the-engine (1338) calls"
)]
pub(crate) use union_conversion::alternative;

use crate::java_hash::{GenericJavaHashMap, GenericJavaHashSet, JavaHashed, JavaLinkedHashSet};
use crate::query::QueryError;
use crate::query::model::ast::{
    Column, Constraint, DynamicOperand, JoinCondition, Operator, Ordering, Query, Source,
    Statement, StaticOperand,
};
use crate::query::model::values::conversion::ILLEGAL_ARGUMENT;

/// The refusal past a depth or size the image's stack was measured to
/// answer (QL §13.5).
const STACK_DEPTH: &str = "R-query-stack-depth";

/// The stack of the normalising thread. The deepest tree the parser
/// builds has 3999 `AND`/`OR`/`NOT` levels plus 500 levels of nesting; the
/// deepest recursion over it (`toString`'s `protect`, which renders every
/// level) takes well under 16 KiB a level.
const STACK_SIZE: usize = 16 * 1024 * 1024 + 4500 * 16 * 1024;

/// Runs `work` on a thread with [`STACK_SIZE`] of stack.
fn on_sized_thread<T: Send>(
    work: impl FnOnce() -> Result<T, QueryError> + Send,
) -> Result<T, QueryError> {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("froe-normalise".to_owned())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, work);
        match worker {
            Ok(worker) => worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(error) => Err(QueryError::refused(
                STACK_DEPTH,
                format!("the thread that normalises the statement could not start: {error}"),
            )),
        }
    })
}

/// `NamePathMapper.getOakPath` as `QueryImpl.getOakPath` calls it: the Oak
/// form of a JCR name or path, or Oak's `IllegalArgumentException`
/// (`"Invalid path: " + path` where `JcrPathParser.validate` fails,
/// `"Invalid path or namespace prefix: " + path` where the mapper returns
/// `null`).
pub(crate) trait OakNames {
    /// `QueryImpl.getOakPath(path)`.
    fn oak_path(&self, path: &str) -> Result<String, QueryError>;
}

/// What `QueryImpl.init` leaves on one query besides the tree.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Initialised {
    /// `selectors`: the selector names in visit order (source left, then
    /// right, then the join condition).
    pub(crate) selector_names: Vec<String>,
    /// `getBindVariableNames()`: the keys of `bindVariableMap`, a
    /// `HashMap`, in its iteration order.
    pub(crate) bind_variable_names: Vec<String>,
    /// `distinctColumns`: `false` for a column of `jcr:score` or of a
    /// property starting with `rep:facet(` (QE §7.4).
    pub(crate) distinct_columns: Vec<bool>,
    /// The names and paths `getOakPath` rejects, each with the exception
    /// Oak raises. Oak normalises lazily (`normalizePropertyName`,
    /// `normalizePath`) where a name is used — `restrict` while preparing,
    /// `currentProperty` while reading a row — so such a name is left as
    /// written here and its exception is the caller's to raise where Oak
    /// raises it.
    pub(crate) invalid_names: Vec<QueryError>,
}

/// `Query.init()` for every query of `statement` (`UnionQueryImpl.init`
/// initialises the left side, then the right), on a sized thread; the
/// queries' results in that order.
///
/// For each query: the constraint is simplified ([`simplify`]), the
/// visitor registers the selectors and binds every reference to one, the
/// columns are bound, `distinctColumns` is set, and every property name
/// and path is put in its Oak form ([`OakNames`]).
///
/// # Errors
///
/// Oak's `IllegalArgumentException` (`Two selectors with the same name: `
/// or `Unknown selector: `, then the name), which the caller wraps as
/// `ParseException(statement + ": " + message)` (QL §1.2 step 5); a
/// refusal when the thread cannot start.
pub(crate) fn init(
    statement: &mut Statement,
    names: &(dyn OakNames + Sync),
) -> Result<Vec<Initialised>, QueryError> {
    on_sized_thread(move || {
        let mut done = Vec::new();
        // The union tree, left before right, without recursion: the
        // alternative nests one union per member.
        let mut pending = vec![statement];
        while let Some(next) = pending.pop() {
            match next {
                Statement::Query(query) => done.push(init_query(query, names)?),
                Statement::Union(union) => {
                    pending.push(&mut union.right);
                    pending.push(&mut union.left);
                }
            }
        }
        Ok(done)
    })
}

/// `QueryImpl.init()` of one query, on the current thread.
fn init_query(query: &mut Query, names: &dyn OakNames) -> Result<Initialised, QueryError> {
    if let Some(constraint) = query.constraint.take() {
        query.constraint = Some(simplify(constraint));
    }
    let mut binder = Binder {
        source: &query.source,
        selector_names: Vec::new(),
        bind_variables: GenericJavaHashSet::new(),
    };
    binder.source(&query.source)?;
    if let Some(constraint) = &query.constraint {
        binder.constraint(constraint)?;
    }
    for ordering in &query.orderings {
        binder.dynamic(&ordering.operand)?;
    }
    // `ColumnImpl` is only bound to the query in the visit; its selector
    // is bound after it.
    for column in &query.columns {
        binder.selector(&column.selector_name)?;
    }
    let distinct_columns = query
        .columns
        .iter()
        .map(|column| {
            column.property_name != "jcr:score" && !column.property_name.starts_with("rep:facet(")
        })
        .collect();
    let Binder {
        selector_names,
        bind_variables,
        ..
    } = binder;
    let mut normaliser = Normaliser {
        names,
        invalid: Vec::new(),
    };
    normaliser.query(query);
    Ok(Initialised {
        selector_names,
        bind_variable_names: bind_variables.into_keys().collect(),
        distinct_columns,
        invalid_names: normaliser.invalid,
    })
}

/// The visitor of `QueryImpl.init` (`AstVisitorBase` order).
struct Binder<'q> {
    /// The query's source, which `bindSelector` searches.
    source: &'q Source,
    selector_names: Vec<String>,
    /// `bindVariableMap`'s keys.
    bind_variables: GenericJavaHashSet<String>,
}

impl Binder<'_> {
    /// `SourceImpl.getExistingSelector(name)`: a join searches its left
    /// side, then its right.
    fn selector(&self, name: &str) -> Result<(), QueryError> {
        let mut pending = vec![self.source];
        while let Some(source) = pending.pop() {
            match source {
                Source::Selector(selector) if selector.selector_name == name => return Ok(()),
                Source::Selector(_) => {}
                Source::Join(join) => {
                    pending.push(&join.right);
                    pending.push(&join.left);
                }
            }
        }
        Err(QueryError::new(
            ILLEGAL_ARGUMENT,
            format!("Unknown selector: {name}"),
        ))
    }

    /// The source: a selector registers its name; a join visits its left
    /// side, its right side, then binds its condition.
    fn source(&mut self, source: &Source) -> Result<(), QueryError> {
        match source {
            Source::Selector(selector) => {
                let name = &selector.selector_name;
                if self.selector_names.contains(name) {
                    return Err(QueryError::new(
                        ILLEGAL_ARGUMENT,
                        format!("Two selectors with the same name: {name}"),
                    ));
                }
                self.selector_names.push(name.clone());
                Ok(())
            }
            Source::Join(join) => {
                self.source(&join.left)?;
                self.source(&join.right)?;
                match &join.condition {
                    JoinCondition::Equi {
                        selector1,
                        selector2,
                        ..
                    }
                    | JoinCondition::SameNode {
                        selector1,
                        selector2,
                        ..
                    } => {
                        self.selector(selector1)?;
                        self.selector(selector2)
                    }
                    JoinCondition::ChildNode { child, parent } => {
                        self.selector(parent)?;
                        self.selector(child)
                    }
                    JoinCondition::DescendantNode {
                        descendant,
                        ancestor,
                    } => {
                        self.selector(descendant)?;
                        self.selector(ancestor)
                    }
                }
            }
        }
    }

    /// A constraint and everything below it, in tree order.
    fn constraint(&mut self, constraint: &Constraint) -> Result<(), QueryError> {
        match constraint {
            Constraint::And(children) | Constraint::Or(children) => {
                children.iter().try_for_each(|child| self.constraint(child))
            }
            Constraint::Not(child) => self.constraint(child),
            Constraint::Comparison {
                operand1, operand2, ..
            } => {
                self.dynamic(operand1)?;
                self.static_operand(operand2);
                Ok(())
            }
            Constraint::In { operand1, operand2 } => {
                self.dynamic(operand1)?;
                for value in operand2 {
                    self.static_operand(value);
                }
                Ok(())
            }
            Constraint::PropertyExistence { selector_name, .. }
            | Constraint::PropertyInexistence { selector_name, .. }
            | Constraint::SameNode { selector_name, .. }
            | Constraint::ChildNode { selector_name, .. }
            | Constraint::DescendantNode { selector_name, .. } => self.selector(selector_name),
            Constraint::FullTextSearch {
                selector_name,
                expression,
                ..
            }
            | Constraint::Spellcheck {
                selector_name,
                expression,
            }
            | Constraint::Suggest {
                selector_name,
                expression,
            }
            | Constraint::Native {
                selector_name,
                expression,
                ..
            }
            | Constraint::Similar {
                selector_name,
                path_expression: expression,
                ..
            } => {
                self.selector(selector_name)?;
                self.static_operand(expression);
                Ok(())
            }
        }
    }

    /// A dynamic operand: the functions visit their operands, the rest bind
    /// their selector.
    fn dynamic(&mut self, operand: &DynamicOperand) -> Result<(), QueryError> {
        match operand {
            DynamicOperand::PropertyValue { selector_name, .. }
            | DynamicOperand::NodeName(selector_name)
            | DynamicOperand::NodeLocalName(selector_name)
            | DynamicOperand::Path(selector_name)
            | DynamicOperand::Score(selector_name) => self.selector(selector_name),
            DynamicOperand::Length(inner)
            | DynamicOperand::LowerCase(inner)
            | DynamicOperand::UpperCase(inner)
            | DynamicOperand::First(inner) => self.dynamic(inner),
            DynamicOperand::Coalesce(first, second) => {
                self.dynamic(first)?;
                self.dynamic(second)
            }
        }
    }

    /// A static operand: a bind variable's name is collected.
    fn static_operand(&mut self, operand: &StaticOperand) {
        if let StaticOperand::BindVariable(name) = operand {
            self.bind_variables.insert(name.clone());
        }
    }
}

/// Puts every name and path of a query in its Oak form.
struct Normaliser<'n> {
    names: &'n dyn OakNames,
    invalid: Vec<QueryError>,
}

impl Normaliser<'_> {
    fn query(&mut self, query: &mut Query) {
        self.source(&mut query.source);
        if let Some(constraint) = &mut query.constraint {
            self.constraint(constraint);
        }
        for Ordering { operand, .. } in &mut query.orderings {
            self.dynamic(operand);
        }
        for Column { property_name, .. } in &mut query.columns {
            self.property_name(property_name);
        }
    }

    fn source(&mut self, source: &mut Source) {
        let mut pending = vec![source];
        while let Some(source) = pending.pop() {
            if let Source::Join(join) = source {
                match &mut join.condition {
                    JoinCondition::Equi {
                        property1,
                        property2,
                        ..
                    } => {
                        self.property_name(property1);
                        self.property_name(property2);
                    }
                    JoinCondition::SameNode { selector2_path, .. } => self.path(selector2_path),
                    JoinCondition::ChildNode { .. } | JoinCondition::DescendantNode { .. } => {}
                }
                pending.push(&mut join.right);
                pending.push(&mut join.left);
            }
        }
    }

    fn constraint(&mut self, constraint: &mut Constraint) {
        match constraint {
            Constraint::And(children) | Constraint::Or(children) => {
                for child in &mut *children {
                    self.constraint(child);
                }
            }
            Constraint::Not(child) => self.constraint(child),
            Constraint::Comparison { operand1, .. } | Constraint::In { operand1, .. } => {
                self.dynamic(operand1);
            }
            Constraint::PropertyExistence { property_name, .. }
            | Constraint::PropertyInexistence { property_name, .. } => {
                self.property_name(property_name);
            }
            Constraint::FullTextSearch {
                relative_path,
                property_name,
                ..
            } => {
                if let Some(path) = relative_path {
                    self.path(path);
                }
                if let Some(name) = property_name {
                    self.property_name(name);
                }
            }
            Constraint::SameNode { path, .. }
            | Constraint::ChildNode { path, .. }
            | Constraint::DescendantNode { path, .. } => self.path(path),
            Constraint::Spellcheck { .. }
            | Constraint::Suggest { .. }
            | Constraint::Similar { .. }
            | Constraint::Native { .. } => {}
        }
    }

    fn dynamic(&mut self, operand: &mut DynamicOperand) {
        match operand {
            DynamicOperand::PropertyValue { property_name, .. } => {
                self.property_name(property_name);
            }
            DynamicOperand::Length(inner)
            | DynamicOperand::LowerCase(inner)
            | DynamicOperand::UpperCase(inner)
            | DynamicOperand::First(inner) => self.dynamic(inner),
            DynamicOperand::Coalesce(first, second) => {
                self.dynamic(first);
                self.dynamic(second);
            }
            DynamicOperand::NodeName(_)
            | DynamicOperand::NodeLocalName(_)
            | DynamicOperand::Path(_)
            | DynamicOperand::Score(_) => {}
        }
    }

    /// `AstElement.normalizePropertyName`, in place.
    fn property_name(&mut self, name: &mut String) {
        match normalize_property_name(name, self.names) {
            Ok(normal) => *name = normal,
            Err(error) => self.invalid.push(error),
        }
    }

    /// `AstElement.normalizePath`, in place.
    fn path(&mut self, path: &mut String) {
        match self.names.oak_path(path) {
            Ok(normal) => *path = normal,
            Err(error) => self.invalid.push(error),
        }
    }
}

/// `AstElement.normalizePropertyName`: `*` kept; a relative property's
/// parent path mapped element by element when it holds a `*`, as a whole
/// otherwise; its last element mapped on its own (`oak-commons`
/// `PathUtils.getParentPath`, `getName`, `elements`, `concat`).
fn normalize_property_name(name: &str, names: &dyn OakNames) -> Result<String, QueryError> {
    let non_relative = |name: &str| {
        if name == "*" {
            Ok(name.to_owned())
        } else {
            names.oak_path(name)
        }
    };
    if !name.contains('/') {
        return non_relative(name);
    }
    let parent = parent_path(name);
    let relative = if parent.contains('*') {
        let mut buffer = String::new();
        let elements = parent.strip_prefix('/').unwrap_or(parent);
        for element in elements.split('/').filter(|element| !element.is_empty()) {
            let element = if element == "*" {
                element.to_owned()
            } else {
                names.oak_path(element)?
            };
            if !element.is_empty() {
                if !buffer.is_empty() {
                    buffer.push('/');
                }
                buffer.push_str(&element);
            }
        }
        buffer
    } else {
        names.oak_path(parent)?
    };
    // `getName`: after the last `/` (a path ending in `/` names "").
    let last = name.rsplit('/').next().unwrap_or(name);
    let last = non_relative(last)?;
    concat(&relative, &last)
}

/// `PathUtils.getParentPath` of a path holding a `/`: before its last
/// `/`, or `/` when that is the first character.
fn parent_path(path: &str) -> &str {
    if path == "/" {
        return path;
    }
    match path.rfind('/') {
        Some(0) => "/",
        Some(position) => &path[..position],
        None => "",
    }
}

/// `PathUtils.concat(parent, sub)`.
fn concat(parent: &str, sub: &str) -> Result<String, QueryError> {
    if parent.is_empty() {
        return Ok(sub.to_owned());
    }
    if sub.is_empty() {
        return Ok(parent.to_owned());
    }
    if sub.starts_with('/') {
        return Err(QueryError::new(
            ILLEGAL_ARGUMENT,
            format!("Cannot append absolute path {sub}"),
        ));
    }
    Ok(if parent == "/" {
        format!("{parent}{sub}")
    } else {
        format!("{parent}/{sub}")
    })
}

/// `ConstraintImpl.simplify()` (QL §10.2), with every override:
///
/// * `AndImpl`: the simplified children in a `LinkedHashSet`, nested
///   `AND`s unwound into it; one left is returned alone.
/// * `OrImpl`: likewise for nested `OR`s; then every `x = v` and
///   `x in(…)` leaves the set and their values gather per operand `x` in a
///   `LinkedHashMap` of `LinkedHashSet`s, re-added **after** the rest in
///   that map's order — one value as `x = v`, more as `x in(…)`.
/// * `NotImpl`: the child simplified, then its `not()` simplified when it
///   has one (`AND` → `OR` of `NOT`s and back, each simplified at once;
///   `NOT x` → `x`; `CONTAINS` ↔ `NOT CONTAINS`); `NOT` of anything else
///   stays.
/// * `InImpl`: one value → `x = v`; otherwise the values through a
///   `HashSet`, rebuilt in its order only when it dropped a duplicate.
///
/// Sets compare by Oak's `equals` ([`JavaHashed`] for [`Constraint`]). The
/// conversion keeps the tree recursion-light along the left-deep chains
/// the parser builds: a level takes over the set of the level below.
pub(crate) fn simplify(constraint: Constraint) -> Constraint {
    simplify_inner(constraint).into_hashed().constraint
}

/// A constraint and its `hashCode()`, computed once.
#[derive(Debug, Clone)]
struct Hashed {
    hash: i32,
    constraint: Constraint,
}

impl Hashed {
    fn new(constraint: Constraint) -> Self {
        Self {
            hash: constraint.java_hash_code(),
            constraint,
        }
    }
}

impl JavaHashed for Hashed {
    fn java_hash_code(&self) -> i32 {
        self.hash
    }

    fn java_equals(&self, other: &Self) -> bool {
        self.constraint.java_equals(&other.constraint)
    }
}

/// `List.hashCode()` over the children's hashes.
fn list_hash<'h>(hashes: impl IntoIterator<Item = &'h Hashed>) -> i32 {
    hashes.into_iter().fold(1i32, |hash, item| {
        hash.wrapping_mul(31).wrapping_add(item.hash)
    })
}

/// A simplified constraint, kept open so that the level above can take it
/// over: an `AND`'s set, an `OR`'s state, or any other constraint.
enum Simple {
    /// `AndImpl.simplify`'s set; one element means that element.
    And(JavaLinkedHashSet<Hashed>),
    /// `OrImpl.simplify`'s state; one constraint means that constraint.
    Or(OrState),
    /// Every other result.
    One(Hashed),
}

impl Simple {
    /// The constraint `simplify()` returns.
    fn into_hashed(self) -> Hashed {
        match self {
            Self::And(set) => {
                let mut items: Vec<Hashed> = set.into_keys().collect();
                if items.len() == 1 {
                    return items.pop().expect("one element");
                }
                let hash = list_hash(&items);
                Hashed {
                    hash,
                    constraint: Constraint::And(items.into_iter().map(|i| i.constraint).collect()),
                }
            }
            Self::Or(state) => {
                let mut items = state.into_constraints();
                if items.len() == 1 {
                    return items.pop().expect("one element");
                }
                let hash = list_hash(&items);
                Hashed {
                    hash,
                    constraint: Constraint::Or(items.into_iter().map(|i| i.constraint).collect()),
                }
            }
            Self::One(hashed) => hashed,
        }
    }
}

/// `OrImpl.simplify`'s `simplified` set after its merge: the constraints
/// that are neither `x = v` nor `x in(…)`, and the merged values per
/// operand. Adding a constraint to it and merging again gives what Oak's
/// re-merge of the re-added `x = v`/`x in(…)` gives: a merged entry's
/// values are a `LinkedHashSet`, so values seen again change nothing, and
/// no other constraint can equal a merged one (their texts differ).
#[derive(Default)]
struct OrState {
    others: JavaLinkedHashSet<Hashed>,
    /// `in`, a `LinkedHashMap`: entries in insertion order.
    merged: Vec<(DynamicOperand, JavaLinkedHashSet<StaticOperand>)>,
    /// The entry of each operand (`DynamicOperandImpl.equals`, by text).
    positions: GenericJavaHashMap<DynamicOperand, usize>,
}

impl OrState {
    fn is_empty(&self) -> bool {
        self.others.is_empty() && self.merged.is_empty()
    }

    /// `simplified.add(simple)`, then the merge.
    fn add(&mut self, item: Hashed) {
        match item.constraint {
            Constraint::Comparison {
                operand1,
                operator: Operator::Equal,
                operand2,
            } => self.merge(operand1, [operand2]),
            Constraint::In { operand1, operand2 } => self.merge(operand1, operand2),
            constraint => {
                self.others.insert(Hashed {
                    hash: item.hash,
                    constraint,
                });
            }
        }
    }

    fn merge(&mut self, operand: DynamicOperand, values: impl IntoIterator<Item = StaticOperand>) {
        let position = if let Some(&position) = self.positions.get(&operand) {
            position
        } else {
            let position = self.merged.len();
            self.positions.insert(operand.clone(), position);
            self.merged.push((operand, JavaLinkedHashSet::new()));
            position
        };
        let set = &mut self.merged[position].1;
        for value in values {
            set.insert(value);
        }
    }

    /// A nested `OR`'s constraints, unwound into this one.
    fn absorb(&mut self, other: Self) {
        for item in other.others.into_keys() {
            self.others.insert(item);
        }
        for (operand, values) in other.merged {
            self.merge(operand, values.into_keys());
        }
    }

    /// The constraints of the simplified `OR`, in order.
    fn into_constraints(self) -> Vec<Hashed> {
        let mut items: Vec<Hashed> = self.others.into_keys().collect();
        for (operand1, values) in self.merged {
            let mut values: Vec<StaticOperand> = values.into_keys().collect();
            let constraint = if values.len() == 1 {
                Constraint::Comparison {
                    operand1,
                    operator: Operator::Equal,
                    operand2: values.pop().expect("one value"),
                }
            } else {
                Constraint::In {
                    operand1,
                    operand2: values,
                }
            };
            items.push(Hashed::new(constraint));
        }
        items
    }
}

/// `simplify()` of `constraint`, open for the level above.
fn simplify_inner(constraint: Constraint) -> Simple {
    match constraint {
        Constraint::And(children) => {
            let mut set = JavaLinkedHashSet::new();
            for child in children {
                match simplify_inner(child) {
                    // The first level below hands over its set.
                    Simple::And(nested) if set.is_empty() => set = nested,
                    Simple::And(nested) => {
                        for item in nested.into_keys() {
                            set.insert(item);
                        }
                    }
                    other => {
                        set.insert(other.into_hashed());
                    }
                }
            }
            Simple::And(set)
        }
        Constraint::Or(children) => {
            let mut state = OrState::default();
            for child in children {
                match simplify_inner(child) {
                    Simple::Or(nested) if state.is_empty() => state = nested,
                    Simple::Or(nested) => state.absorb(nested),
                    other => state.add(other.into_hashed()),
                }
            }
            Simple::Or(state)
        }
        Constraint::Not(child) => {
            let simple = simplify_inner(*child).into_hashed().constraint;
            match negation(simple) {
                // `not.simplify()`: an `AND`/`OR`'s `not()` is simplified
                // already, and is simplified again.
                Ok(not) => simplify_inner(not),
                Err(simple) => Simple::One(Hashed::new(Constraint::Not(Box::new(simple)))),
            }
        }
        Constraint::In { operand1, operand2 } => {
            Simple::One(Hashed::new(simplify_in(operand1, operand2)))
        }
        other => Simple::One(Hashed::new(other)),
    }
}

/// `ConstraintImpl.not()`: the simpler negation, or the constraint back
/// when there is none.
fn negation(constraint: Constraint) -> Result<Constraint, Constraint> {
    let negated = |children: Vec<Constraint>| -> Vec<Constraint> {
        children
            .into_iter()
            .map(|child| Constraint::Not(Box::new(child)))
            .collect()
    };
    match constraint {
        // `new OrImpl(list).simplify()`, `new AndImpl(list).simplify()`.
        Constraint::And(children) => Ok(simplify(Constraint::Or(negated(children)))),
        Constraint::Or(children) => Ok(simplify(Constraint::And(negated(children)))),
        Constraint::Not(child) => Ok(*child),
        Constraint::FullTextSearch {
            selector_name,
            relative_path,
            property_name,
            expression,
            negated,
        } => Ok(Constraint::FullTextSearch {
            selector_name,
            relative_path,
            property_name,
            expression,
            negated: !negated,
        }),
        other => Err(other),
    }
}

/// `InImpl.simplify()`.
fn simplify_in(operand1: DynamicOperand, mut operand2: Vec<StaticOperand>) -> Constraint {
    if operand2.len() == 1 {
        return Constraint::Comparison {
            operand1,
            operator: Operator::Equal,
            operand2: operand2.pop().expect("one value"),
        };
    }
    let set = GenericJavaHashSet::copy_of_collection(operand2.iter().cloned());
    if set.len() == 1 {
        return Constraint::Comparison {
            operand1,
            operator: Operator::Equal,
            operand2: set.into_keys().next().expect("one value"),
        };
    }
    if set.len() != operand2.len() {
        operand2 = set.into_keys().collect();
    }
    Constraint::In { operand1, operand2 }
}

#[cfg(test)]
mod tests;
