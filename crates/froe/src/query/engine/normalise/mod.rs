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

mod union_conversion;

pub(crate) use union_conversion::alternative;

use std::cell::{Cell, OnceCell};
use std::collections::HashSet;
use std::rc::Rc;

use crate::java_hash::{GenericJavaHashMap, GenericJavaHashSet, JavaHashed, JavaLinkedHashSet};
use crate::query::QueryError;
use crate::query::model::ast::{
    Constraint, DynamicOperand, JavaString, JoinCondition, Operator, Query, Source, Statement,
    StaticOperand,
};
use crate::query::model::values::JavaText;
use crate::query::model::values::conversion::{ILLEGAL_ARGUMENT, OakPathMapper};
use crate::writer::content_edit::SessionNamespaces;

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
    // The worker's operation count is the caller's (`work`, tests only).
    #[cfg(test)]
    let work = move || {
        let result = work();
        (result, crate::query::model::ast::work::take())
    };
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("froe-normalise".to_owned())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, work);
        match worker {
            #[cfg(test)]
            Ok(worker) => {
                let (result, ticks) = worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                crate::query::model::ast::work::add(ticks);
                result
            }
            #[cfg(not(test))]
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
///
/// The path is a Java string: an `XPath` name escape can leave a lone
/// surrogate in it. Neither `JcrPathParser` nor the mapper looks at such a
/// unit (only `XMLChar.isValidNCName` of a prefix does, and neither a
/// surrogate nor a private-use character is a name character), so each
/// stands in as a character the path does not hold
/// ([`JavaText::map_opaque`]) and the message keeps it.
pub(crate) trait OakNames {
    /// `QueryImpl.getOakPath(path)`.
    fn oak_path(&self, path: &JavaText) -> Result<JavaText, QueryError>;
}

/// `prefix + text`, a Java message.
fn message(prefix: &str, text: &JavaText) -> JavaText {
    let mut message = JavaText::from(prefix);
    message.push_text(text);
    message
}

/// The session's [`OakNames`]: `NamePathMapperImpl.getOakPath`, which
/// first validates the JCR path (`JcrPathParser.validate`), then maps it
/// through the store's namespaces.
#[derive(Clone, Copy)]
pub(crate) struct MapperNames<'m>(pub(crate) &'m dyn OakPathMapper);

impl OakNames for MapperNames<'_> {
    fn oak_path(&self, path: &JavaText) -> Result<JavaText, QueryError> {
        let valid = path
            .map_opaque(|path| SessionNamespaces::validate_path(path).then(String::new))
            .is_some();
        if !valid {
            return Err(QueryError::new(
                ILLEGAL_ARGUMENT,
                message("Invalid path: ", path),
            ));
        }
        path.map_opaque(|path| self.0.oak_path(path))
            .ok_or_else(|| {
                QueryError::new(
                    ILLEGAL_ARGUMENT,
                    message("Invalid path or namespace prefix: ", path),
                )
            })
    }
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
    /// Whether the query's `ISSAMENODE` join conditions are bound to
    /// another query's selectors: `SameNodeJoinConditionImpl` has no
    /// `copyOf`, so the original and every copy of the `OR` to `UNION`
    /// alternative share one, and each `init` re-binds it (set by the
    /// driver, `parse_query`).
    pub(crate) same_node_bound_elsewhere: bool,
}

/// `Query.init()` for every query of `statement` (`UnionQueryImpl.init`
/// initialises the left side, then the right), on a sized thread; the
/// queries' results in that order.
///
/// For each query: the constraint is simplified ([`simplify`]), the
/// visitor registers the selectors and binds every reference to one, the
/// columns are bound and `distinctColumns` is set. The names and paths
/// stay as written, in the tree and its text: Oak's nodes keep them and
/// put them in their Oak form only where they are used
/// (`AstElement.normalizePropertyName`, `normalizePath`; the engine calls
/// [`normalize_property_name`] and [`OakNames::oak_path`] there), so an
/// invalid one throws where Oak uses it, or never.
///
/// # Errors
///
/// Oak's `IllegalArgumentException` (`Two selectors with the same name: `
/// or `Unknown selector: `, then the name), which the caller wraps as
/// `ParseException(statement + ": " + message)` (QL §1.2 step 5); a
/// refusal when the thread cannot start.
pub(crate) fn init(statement: &mut Statement) -> Result<Vec<Initialised>, QueryError> {
    on_sized_thread(move || {
        let mut done = Vec::new();
        // The union tree, left before right, without recursion: the
        // alternative nests one union per member.
        let mut pending = vec![statement];
        while let Some(next) = pending.pop() {
            match next {
                Statement::Query(query) => done.push(init_query(query)?),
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
fn init_query(query: &mut Query) -> Result<Initialised, QueryError> {
    if let Some(constraint) = query.constraint.take() {
        query.constraint = Some(simplify(constraint)?);
    }
    let all_selectors = collect_selector_names(&query.source);
    let mut binder = Binder {
        all_selectors,
        selector_names: Vec::new(),
        seen_selectors: HashSet::new(),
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
            column.property_name != "jcr:score"
                && !column.property_name.lossy().starts_with("rep:facet(")
        })
        .collect();
    let Binder {
        selector_names,
        bind_variables,
        ..
    } = binder;
    Ok(Initialised {
        selector_names,
        bind_variable_names: bind_variables.into_keys().collect(),
        distinct_columns,
        same_node_bound_elsewhere: false,
    })
}

/// Collects all selector names in `source` iteratively so
/// [`Binder::selector`] can check `getExistingSelector` semantics in O(1).
fn collect_selector_names(source: &Source) -> HashSet<&str> {
    let mut names = HashSet::new();
    let mut pending = vec![source];
    while let Some(current) = pending.pop() {
        match current {
            Source::Selector(selector) => {
                names.insert(selector.selector_name.as_str());
            }
            Source::Join(join) => {
                pending.push(&join.right);
                pending.push(&join.left);
            }
        }
    }
    names
}

/// The visitor of `QueryImpl.init` (`AstVisitorBase` order).
struct Binder<'q> {
    /// Every selector name in the query's root `source`, for O(1) lookup.
    all_selectors: HashSet<&'q str>,
    selector_names: Vec<String>,
    /// Duplicate-selector lookup alongside `selector_names` to preserve order.
    seen_selectors: HashSet<String>,
    /// `bindVariableMap`'s keys.
    bind_variables: GenericJavaHashSet<String>,
}

impl Binder<'_> {
    /// `SourceImpl.getExistingSelector(name)`: any selector in the query's
    /// source tree.
    fn selector(&self, name: &str) -> Result<(), QueryError> {
        if self.all_selectors.contains(name) {
            return Ok(());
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
                if !self.seen_selectors.insert(name.clone()) {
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

/// `AstElement.normalizePropertyName`: `*` kept; a relative property's
/// parent path mapped element by element when it holds a `*`, as a whole
/// otherwise; its last element mapped on its own (`oak-commons`
/// `PathUtils.getParentPath`, `getName`, `elements`, `concat`).
///
/// The name is a Java string and the work is unit by unit, as Oak's is.
pub(crate) fn normalize_property_name(
    name: &JavaText,
    names: &dyn OakNames,
) -> Result<JavaText, QueryError> {
    let non_relative = |name: &[u16]| {
        let name = JavaText::from_units(name);
        if name == "*" {
            Ok(name)
        } else {
            names.oak_path(&name)
        }
    };
    let units = name.units();
    if !units.contains(&SLASH) {
        return non_relative(&units);
    }
    let parent = parent_path(&units);
    let relative = if parent.contains(&u16::from(b'*')) {
        let mut buffer: Vec<u16> = Vec::new();
        let elements = parent.strip_prefix(&[SLASH]).unwrap_or(parent);
        for element in elements
            .split(|&unit| unit == SLASH)
            .filter(|element| !element.is_empty())
        {
            let element = if element == [u16::from(b'*')] {
                JavaText::from_units(element)
            } else {
                names.oak_path(&JavaText::from_units(element))?
            };
            if !element.is_empty() {
                if !buffer.is_empty() {
                    buffer.push(SLASH);
                }
                buffer.extend_from_slice(&element.units());
            }
        }
        JavaText::from_units(&buffer)
    } else {
        names.oak_path(&JavaText::from_units(parent))?
    };
    // `getName`: after the last `/` (a path ending in `/` names "").
    let last = units.rsplit(|&unit| unit == SLASH).next().unwrap_or(&units);
    let last = non_relative(last)?;
    concat(&relative, &last)
}

/// `/`.
const SLASH: u16 = b'/' as u16;

/// `PathUtils.getParentPath` of a path holding a `/`: before its last
/// `/`, or `/` when that is the first character.
fn parent_path(path: &[u16]) -> &[u16] {
    if path == [SLASH] {
        return path;
    }
    match path.iter().rposition(|&unit| unit == SLASH) {
        Some(0) => &path[..1],
        Some(position) => &path[..position],
        None => &[],
    }
}

/// `PathUtils.concat(parent, sub)` of two Java strings.
///
/// # Errors
///
/// `IllegalArgumentException("Cannot append absolute path " + sub)`.
pub(crate) fn concat(parent: &JavaText, sub: &JavaText) -> Result<JavaText, QueryError> {
    if parent.is_empty() {
        return Ok(sub.clone());
    }
    if sub.is_empty() {
        return Ok(parent.clone());
    }
    if sub.lossy().starts_with('/') {
        return Err(QueryError::new(
            ILLEGAL_ARGUMENT,
            message("Cannot append absolute path ", sub),
        ));
    }
    let mut path = parent.clone();
    if *parent != "/" {
        path.push('/');
    }
    path.push_text(sub);
    Ok(path)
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
/// Maximum cumulative equality/set work steps permitted inside [`simplify`]
/// before refusing with [`STACK_DEPTH`] to bound crafted hash collisions.
const MAX_SIMPLIFY_WORK_STEPS: usize = 500_000;

/// Shared work budget threaded through [`simplify`] and its `JavaHashed` keys.
#[derive(Clone, Default)]
struct SimplifyBudget(Rc<Cell<usize>>);

impl SimplifyBudget {
    fn new() -> Self {
        Self(Rc::new(Cell::new(0)))
    }

    fn record(&self, steps: usize) -> bool {
        let current = self.0.get();
        if current > MAX_SIMPLIFY_WORK_STEPS {
            return true;
        }
        let next = current.saturating_add(steps);
        self.0.set(next);
        next > MAX_SIMPLIFY_WORK_STEPS
    }

    fn is_over_budget(&self) -> bool {
        self.0.get() > MAX_SIMPLIFY_WORK_STEPS
    }

    fn check(&self) -> Result<(), QueryError> {
        if self.is_over_budget() {
            return Err(QueryError::refused(
                STACK_DEPTH,
                "constraint simplification work budget exceeded",
            ));
        }
        Ok(())
    }
}

/// Wrapper for [`StaticOperand`] inside [`simplify_in`] and [`OrState::merge`]
/// sets that charges proportional comparison work into [`SimplifyBudget`].
#[derive(Clone)]
struct BudgetedStaticOperand {
    operand: StaticOperand,
    budget: SimplifyBudget,
}

impl JavaHashed for BudgetedStaticOperand {
    fn java_hash_code(&self) -> i32 {
        self.operand.java_hash_code()
    }

    fn java_equals(&self, other: &Self) -> bool {
        if self.budget.is_over_budget() {
            return true;
        }
        let cost = 1 + self
            .operand
            .work_units()
            .saturating_add(other.operand.work_units())
            / 64;
        if self.budget.record(cost) {
            return true;
        }
        self.operand.java_equals(&other.operand)
    }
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
pub(crate) fn simplify(constraint: Constraint) -> Result<Constraint, QueryError> {
    let budget = SimplifyBudget::new();
    let simple = simplify_inner(constraint, false, &budget)?;
    budget.check()?;
    let polar = simple.into_polar(&budget)?;
    budget.check()?;
    let out = into_constraint(&polar, false);
    budget.check()?;
    Ok(out)
}

/// `List.hashCode()` over polar nodes in polarity `flip`.
fn list_hash_polar<'p>(items: impl IntoIterator<Item = &'p PolarNode>, flip: bool) -> i32 {
    items.into_iter().fold(1i32, |hash, item| {
        hash.wrapping_mul(31)
            .wrapping_add(item.hash_with_polarity(flip))
    })
}

fn negate_leaf_constraint(constraint: &Constraint) -> Constraint {
    match constraint {
        Constraint::Not(child) => (**child).clone(),
        Constraint::FullTextSearch { .. } => {
            let mut copy = constraint.clone();
            if let Constraint::FullTextSearch { negated, .. } = &mut copy {
                *negated = !*negated;
            }
            copy
        }
        other => Constraint::Not(Box::new(other.clone())),
    }
}

/// A simplified constraint paired with a polarity flag so De Morgan negation
/// over `OR`/`AND` flips in O(1) without re-walking or re-hashing subtrees.
#[derive(Clone)]
struct PolarNode {
    negated: bool,
    node: Rc<Node>,
}

struct Node {
    pos_hash: i32,
    budget: SimplifyBudget,
    kind: NodeKind,
}

struct LeafData {
    constraint: Constraint,
    negated: OnceCell<(i32, Constraint)>,
}

enum NodeKind {
    And {
        items: Vec<PolarNode>,
        negated: OnceCell<PolarNode>,
    },
    Or {
        items: Vec<PolarNode>,
        neg_hash: i32,
    },
    Leaf(Box<LeafData>),
}

enum Resolved<'a> {
    /// `(is_and, items, flip)`
    Group(bool, &'a [PolarNode], bool),
    Leaf(&'a Constraint),
}

impl Node {
    fn negated_leaf(leaf: &LeafData) -> &(i32, Constraint) {
        leaf.negated.get_or_init(|| {
            let c = negate_leaf_constraint(&leaf.constraint);
            (c.java_hash_code(), c)
        })
    }

    fn neg_hash(&self) -> i32 {
        match &self.kind {
            NodeKind::Or { neg_hash, .. } => *neg_hash,
            NodeKind::And { items, negated } => negated
                .get_or_init(|| negate_and_items(items, &self.budget))
                .java_hash_code(),
            NodeKind::Leaf(leaf) => Self::negated_leaf(leaf).0,
        }
    }
}

impl PolarNode {
    fn leaf(constraint: Constraint, negated: bool, budget: &SimplifyBudget) -> Self {
        let pos_hash = constraint.java_hash_code();
        let kind = NodeKind::Leaf(Box::new(LeafData {
            constraint,
            negated: OnceCell::new(),
        }));
        Self {
            negated,
            node: Rc::new(Node {
                pos_hash,
                budget: budget.clone(),
                kind,
            }),
        }
    }

    fn or(items: Vec<PolarNode>, negated: bool, budget: &SimplifyBudget) -> Self {
        let pos_hash = list_hash_polar(&items, false);
        let neg_hash = list_hash_polar(&items, true);
        let kind = NodeKind::Or { items, neg_hash };
        Self {
            negated,
            node: Rc::new(Node {
                pos_hash,
                budget: budget.clone(),
                kind,
            }),
        }
    }

    fn negate(mut self) -> Self {
        self.negated = !self.negated;
        self
    }

    fn hash_with_polarity(&self, flip: bool) -> i32 {
        if self.negated ^ flip {
            self.node.neg_hash()
        } else {
            self.node.pos_hash
        }
    }

    fn resolve(self, budget: &SimplifyBudget) -> Result<Self, QueryError> {
        if self.negated
            && let NodeKind::And { items, negated } = &self.node.kind
        {
            let resolved = negated
                .get_or_init(|| negate_and_items(items, budget))
                .clone();
            budget.check()?;
            return Ok(resolved);
        }
        Ok(self)
    }

    fn resolved_view(&self, flip: bool) -> Resolved<'_> {
        match (self.negated ^ flip, &self.node.kind) {
            (false, NodeKind::And { items, .. }) => Resolved::Group(true, items, false),
            (true, NodeKind::Or { items, .. }) => Resolved::Group(true, items, true),
            (false, NodeKind::Or { items, .. }) => Resolved::Group(false, items, false),
            (true, NodeKind::And { items, negated }) => negated
                .get_or_init(|| negate_and_items(items, &self.node.budget))
                .resolved_view(false),
            (false, NodeKind::Leaf(leaf)) => Resolved::Leaf(&leaf.constraint),
            (true, NodeKind::Leaf(leaf)) => Resolved::Leaf(&Node::negated_leaf(leaf).1),
        }
    }

    fn equals_with_polarity(&self, self_flip: bool, other: &Self, other_flip: bool) -> bool {
        if self.node.budget.is_over_budget() {
            return true;
        }
        if (self.negated ^ self_flip) == (other.negated ^ other_flip)
            && Rc::ptr_eq(&self.node, &other.node)
        {
            return true;
        }
        if self.node.budget.record(1) {
            return true;
        }
        if self.hash_with_polarity(self_flip) != other.hash_with_polarity(other_flip) {
            return self.node.budget.is_over_budget();
        }
        match (
            self.resolved_view(self_flip),
            other.resolved_view(other_flip),
        ) {
            (Resolved::Group(aa, a, af), Resolved::Group(ba, b, bf)) => {
                if aa != ba || a.len() != b.len() {
                    return self.node.budget.is_over_budget();
                }
                for (x, y) in a.iter().zip(b) {
                    if !x.equals_with_polarity(af, y, bf) {
                        return self.node.budget.is_over_budget();
                    }
                    if self.node.budget.is_over_budget() {
                        return true;
                    }
                }
                true
            }
            (Resolved::Leaf(a), Resolved::Leaf(b)) => {
                let cost = 1 + a.work_units().saturating_add(b.work_units()) / 64;
                if self.node.budget.record(cost) {
                    return true;
                }
                a.java_equals(b)
            }
            _ => self.node.budget.is_over_budget(),
        }
    }
}

impl JavaHashed for PolarNode {
    fn java_hash_code(&self) -> i32 {
        self.hash_with_polarity(false)
    }

    fn java_equals(&self, other: &Self) -> bool {
        self.equals_with_polarity(false, other, false)
    }
}

fn negate_and_items(items: &[PolarNode], budget: &SimplifyBudget) -> PolarNode {
    let mut state = OrState::default();
    for item in items {
        if absorb_into_or(&mut state, Simple::One(item.clone().negate()), budget).is_err() {
            return items
                .first()
                .cloned()
                .map_or_else(|| PolarNode::or(Vec::new(), true, budget), PolarNode::negate);
        }
    }
    Simple::Or(state).into_polar(budget).unwrap_or_else(|_| {
        items
            .first()
            .cloned()
            .map_or_else(|| PolarNode::or(Vec::new(), true, budget), PolarNode::negate)
    })
}

/// A simplified constraint, kept open so that the level above can take it
/// over: an `AND`'s set, an `OR`'s state, or any other constraint.
enum Simple {
    /// `AndImpl.simplify`'s set; one element means that element.
    And(JavaLinkedHashSet<PolarNode>),
    /// `OrImpl.simplify`'s state; one constraint means that constraint.
    Or(OrState),
    /// Every other result.
    One(PolarNode),
}

impl Simple {
    /// The polar node `simplify()` represents.
    fn into_polar(self, budget: &SimplifyBudget) -> Result<PolarNode, QueryError> {
        match self {
            Self::And(set) => {
                let mut items: Vec<PolarNode> = set.into_keys().collect();
                if items.len() == 1 {
                    return Ok(items.pop().expect("one element"));
                }
                let pos_hash = list_hash_polar(&items, false);
                let kind = NodeKind::And {
                    items,
                    negated: OnceCell::new(),
                };
                Ok(PolarNode {
                    negated: false,
                    node: Rc::new(Node {
                        pos_hash,
                        budget: budget.clone(),
                        kind,
                    }),
                })
            }
            Self::Or(state) => {
                let mut items = state.into_polar_nodes(budget)?;
                if items.len() == 1 {
                    Ok(items.pop().expect("one element"))
                } else {
                    Ok(PolarNode::or(items, false, budget))
                }
            }
            Self::One(polar) => polar.resolve(budget),
        }
    }
}

#[inline(never)]
fn into_constraint(polar: &PolarNode, flip: bool) -> Constraint {
    match polar.resolved_view(flip) {
        Resolved::Group(is_and, items, child_flip) => {
            let children = items
                .iter()
                .map(|item| into_constraint(item, child_flip))
                .collect();
            if is_and {
                Constraint::And(children)
            } else {
                Constraint::Or(children)
            }
        }
        Resolved::Leaf(constraint) => constraint.clone(),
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
    others: JavaLinkedHashSet<PolarNode>,
    /// `in`, a `LinkedHashMap`: entries in insertion order.
    merged: Vec<(DynamicOperand, JavaLinkedHashSet<BudgetedStaticOperand>)>,
    /// The entry of each operand (`DynamicOperandImpl.equals`, by text).
    positions: GenericJavaHashMap<DynamicOperand, usize>,
}

impl OrState {
    fn is_empty(&self) -> bool {
        self.others.is_empty() && self.merged.is_empty()
    }

    /// `simplified.add(simple)`, then the merge.
    fn add(&mut self, item: PolarNode, budget: &SimplifyBudget) -> Result<(), QueryError> {
        let item = item.resolve(budget)?;
        if !item.negated
            && let NodeKind::Leaf(leaf) = &item.node.kind
        {
            match &leaf.constraint {
                Constraint::Comparison {
                    operand1,
                    operator: Operator::Equal,
                    operand2,
                } => return self.merge(operand1.clone(), [operand2.clone()], budget),
                Constraint::In { operand1, operand2 } => {
                    return self.merge(operand1.clone(), operand2.iter().cloned(), budget);
                }
                _ => {}
            }
        }
        if budget.record(1) {
            return budget.check();
        }
        self.others.insert(item);
        budget.check()
    }

    fn merge(
        &mut self,
        operand: DynamicOperand,
        values: impl IntoIterator<Item = StaticOperand>,
        budget: &SimplifyBudget,
    ) -> Result<(), QueryError> {
        if budget.record(1) {
            return budget.check();
        }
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
            let cost = 1 + value.work_units() / 64;
            if budget.record(cost) {
                return budget.check();
            }
            set.insert(BudgetedStaticOperand {
                operand: value,
                budget: budget.clone(),
            });
            budget.check()?;
        }
        Ok(())
    }

    /// A nested `OR`'s constraints, unwound into this one.
    fn absorb(&mut self, other: Self, budget: &SimplifyBudget) -> Result<(), QueryError> {
        for item in other.others.into_keys() {
            if budget.record(1) {
                return budget.check();
            }
            self.others.insert(item);
            budget.check()?;
        }
        for (operand, values) in other.merged {
            self.merge(operand, values.into_keys().map(|entry| entry.operand), budget)?;
        }
        Ok(())
    }

    /// The constraints of the simplified `OR`, in order.
    fn into_polar_nodes(self, budget: &SimplifyBudget) -> Result<Vec<PolarNode>, QueryError> {
        budget.check()?;
        let mut items: Vec<PolarNode> = self.others.into_keys().collect();
        for (operand1, values) in self.merged {
            let mut values: Vec<StaticOperand> =
                values.into_keys().map(|entry| entry.operand).collect();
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
            items.push(PolarNode::leaf(constraint, false, budget));
        }
        Ok(items)
    }
}

fn absorb_into_and(
    set: &mut JavaLinkedHashSet<PolarNode>,
    child: Simple,
    budget: &SimplifyBudget,
) -> Result<(), QueryError> {
    budget.check()?;
    match child {
        // The first level below hands over its set.
        Simple::And(nested) if set.is_empty() => *set = nested,
        Simple::And(nested) => {
            for item in nested.into_keys() {
                if budget.record(1) {
                    return budget.check();
                }
                set.insert(item);
                budget.check()?;
            }
        }
        // A child that collapsed into an `AND` (an `OR` of equal `AND`s, or a
        // negated `OR`) is unwound too: Oak tests `simple instanceof AndImpl`.
        other => {
            let polar = other.into_polar(budget)?;
            if let Resolved::Group(true, items, flip) = polar.resolved_view(false) {
                for item in items {
                    if budget.record(1) {
                        return budget.check();
                    }
                    set.insert(if flip {
                        item.clone().negate()
                    } else {
                        item.clone()
                    });
                    budget.check()?;
                }
            } else {
                if budget.record(1) {
                    return budget.check();
                }
                set.insert(polar);
                budget.check()?;
            }
        }
    }
    Ok(())
}

fn absorb_into_or(
    state: &mut OrState,
    child: Simple,
    budget: &SimplifyBudget,
) -> Result<(), QueryError> {
    budget.check()?;
    match child {
        Simple::Or(nested) if state.is_empty() => *state = nested,
        Simple::Or(nested) => state.absorb(nested, budget)?,
        // A child that collapsed into an `OR` (an `AND` of equal `OR`s, or a
        // negated `AND`) is unwound too (`simple instanceof OrImpl`).
        other => {
            let polar = other.into_polar(budget)?;
            if !polar.negated
                && let NodeKind::Or { items, .. } = &polar.node.kind
            {
                for item in items {
                    state.add(item.clone(), budget)?;
                }
            } else {
                state.add(polar, budget)?;
            }
        }
    }
    Ok(())
}

/// `simplify()` of `constraint` under polarity `negated`, open for the level
/// above.
fn simplify_inner(
    constraint: Constraint,
    negated: bool,
    budget: &SimplifyBudget,
) -> Result<Simple, QueryError> {
    budget.check()?;
    match constraint {
        Constraint::And(children) if !negated => {
            let mut set = JavaLinkedHashSet::new();
            for child in children {
                let simplified = simplify_inner(child, false, budget)?;
                absorb_into_and(&mut set, simplified, budget)?;
            }
            Ok(Simple::And(set))
        }
        Constraint::And(children) => {
            let mut state = OrState::default();
            for child in children {
                let simplified = simplify_inner(child, true, budget)?;
                absorb_into_or(&mut state, simplified, budget)?;
            }
            Ok(Simple::Or(state))
        }
        Constraint::Or(children) => {
            let mut state = OrState::default();
            for child in children {
                let simplified = simplify_inner(child, false, budget)?;
                absorb_into_or(&mut state, simplified, budget)?;
            }
            if negated {
                negate_or_state(state, budget)
            } else {
                Ok(Simple::Or(state))
            }
        }
        Constraint::Not(child) => simplify_inner(*child, !negated, budget),
        Constraint::In { operand1, operand2 } => {
            let simplified = simplify_in(operand1, operand2, budget)?;
            Ok(Simple::One(PolarNode::leaf(simplified, negated, budget)))
        }
        mut fts @ Constraint::FullTextSearch { .. } => {
            if let Constraint::FullTextSearch {
                negated: fts_negated,
                ..
            } = &mut fts
            {
                *fts_negated ^= negated;
            }
            Ok(Simple::One(PolarNode::leaf(fts, false, budget)))
        }
        other => Ok(Simple::One(PolarNode::leaf(other, negated, budget))),
    }
}

fn negate_or_state(state: OrState, budget: &SimplifyBudget) -> Result<Simple, QueryError> {
    let mut items = state.into_polar_nodes(budget)?;
    if items.len() == 1 {
        Ok(Simple::One(items.pop().expect("one element").negate()))
    } else {
        Ok(Simple::One(PolarNode::or(items, true, budget)))
    }
}

/// `InImpl.simplify()`.
fn simplify_in(
    operand1: DynamicOperand,
    mut operand2: Vec<StaticOperand>,
    budget: &SimplifyBudget,
) -> Result<Constraint, QueryError> {
    if operand2.len() == 1 {
        return Ok(Constraint::Comparison {
            operand1,
            operator: Operator::Equal,
            operand2: operand2.pop().expect("one value"),
        });
    }
    // Match `GenericJavaHashSet::copy_of_collection`'s initial capacity so
    // non-budgeted iteration order stays identical to Oak.
    let initial_capacity = (operand2.len().max(12) * 4).div_ceil(3);
    let mut set = GenericJavaHashSet::with_initial_capacity(initial_capacity);
    for value in &operand2 {
        let cost = 1 + value.work_units() / 64;
        if budget.record(cost) {
            budget.check()?;
        }
        set.insert(BudgetedStaticOperand {
            operand: value.clone(),
            budget: budget.clone(),
        });
        budget.check()?;
    }
    if set.len() == 1 {
        return Ok(Constraint::Comparison {
            operand1,
            operator: Operator::Equal,
            operand2: set.into_keys().next().expect("one value").operand,
        });
    }
    if set.len() != operand2.len() {
        operand2 = set.into_keys().map(|entry| entry.operand).collect();
    }
    Ok(Constraint::In { operand1, operand2 })
}

#[cfg(test)]
mod normalise_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod r14_1_tests {
    use std::time::Instant;

    use super::*;
    use crate::query::model::ast::{Column, Join, JoinType, QueryOptions, Selector};

    fn make_selector(name: &str) -> Source {
        Source::Selector(Selector {
            node_type: "nt:base".to_owned(),
            node_type_name: Some("nt:base".to_owned()),
            selector_name: name.to_owned(),
            matches_all_types: true,
            is_mixin: false,
            supertypes: GenericJavaHashSet::new(),
            primary_types: GenericJavaHashSet::new(),
            mixin_types: GenericJavaHashSet::new(),
        })
    }

    fn make_chain_query(names: &[String], last_condition_selector: Option<&str>) -> Statement {
        let mut source = make_selector(&names[0]);
        for i in 1..names.len() {
            let parent = if i + 1 == names.len()
                && let Some(override_name) = last_condition_selector
            {
                override_name.to_owned()
            } else {
                names[i - 1].clone()
            };
            source = Source::Join(Box::new(Join {
                left: source,
                right: make_selector(&names[i]),
                join_type: JoinType::Inner,
                condition: JoinCondition::ChildNode {
                    child: names[i].clone(),
                    parent,
                },
            }));
        }
        Statement::Query(Query {
            columns: vec![Column {
                selector_name: names[names.len() - 1].clone(),
                property_name: JavaText::from("jcr:path"),
                column_name: JavaText::from("jcr:path"),
                facet: false,
            }],
            source,
            constraint: Some(Constraint::Comparison {
                operand1: DynamicOperand::PropertyValue {
                    selector_name: names[names.len() - 1].clone(),
                    property_name: JavaText::from("p"),
                    property_type: None,
                },
                operator: Operator::Equal,
                operand2: StaticOperand::BindVariable("v".to_owned()),
            }),
            orderings: Vec::new(),
            distinct: false,
            explain: false,
            measure: false,
            internal: false,
            options: QueryOptions::default(),
            statement: JavaText::from("select * from [nt:base]"),
            limit: None,
            offset: None,
        })
    }

    #[test]
    fn init_binds_2000_selector_source_linearly_and_preserves_selector_errors() {
        on_sized_thread(|| {
            let names: Vec<String> = (0..2_000).map(|i| format!("s{i}")).collect();
            let mut statement = make_chain_query(&names, None);
            let started = Instant::now();
            let done = init(&mut statement).expect("2000 selectors bind");
            assert!(
                started.elapsed().as_secs_f64() < 1.0,
                "2000-selector init took {:?}",
                started.elapsed()
            );
            assert_eq!(done[0].selector_names, names);
            assert_eq!(done[0].bind_variable_names, vec!["v".to_owned()]);

            let mut dup_names = names.clone();
            dup_names[1_999] = "s0".to_owned();
            let mut dup_stmt = make_chain_query(&dup_names, None);
            let dup_err = init(&mut dup_stmt).expect_err("duplicate selector must fail");
            assert_eq!(dup_err.java_class, ILLEGAL_ARGUMENT);
            assert_eq!(
                dup_err.message.lossy(),
                "Two selectors with the same name: s0"
            );

            let mut unknown_stmt = make_chain_query(&names, Some("missing"));
            let unknown_err = init(&mut unknown_stmt).expect_err("unknown selector must fail");
            assert_eq!(unknown_err.java_class, ILLEGAL_ARGUMENT);
            assert_eq!(unknown_err.message.lossy(), "Unknown selector: missing");
            Ok(())
        })
        .expect("test thread");
    }
}
