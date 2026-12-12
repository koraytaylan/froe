//! `NodeTypeIndex` and `ReferenceIndex`: their costs, their lookups over
//! the node-type and reference property indexes, and their plan text.
//!
//! QI §2.5–§2.6 and QE §6.3–§6.4 specify it. Task 1337
//! `answer-node-type-and-reference-indexes` of plan 0013 filled it, ported
//! from Oak 1.90.0 `oak-core` `plugins/index/nodetype/NodeTypeIndex.java`,
//! `NodeTypeIndexLookup.java` and `plugins/index/property/PropertyIndexLookup.java`
//! (Apache-2.0, read at the `jackrabbit-oak-1.90.0` tag):
//!
//! * here — `NodeTypeIndex` over `PropertyIndexLookup`'s
//!   `getIndexNode`, `isIndexed`, `getCost` and `query` for
//!   `jcr:primaryType` and `jcr:mixinTypes`;
//! * [`reference`] — `ReferenceIndex`.
//!
//! Both are simple `QueryIndex`es: [`QueryIndex::plans`] answers the one
//! plan whose [`IndexPlan::simple_cost`] is `getCost`, `+∞` included,
//! because the engine's selection compares it as Oak does (QE §5.1).
//!
//! **Raw order.** `getIndexNode` visits the children of each `oak:index`
//! it looks in through `getChildNodeEntries()`, the map record's own order
//! (QI §2.8); [`planner_definition_entries`] reads exactly that, at the
//! root and at every ancestor `isIndexed` tries. The reference index never
//! enumerates: it reads the fixed `/oak:index/reference`.
//!
//! The paths come from the strategies of [`super::property`] (task 1335):
//! the mirror and unique `query` iterables in a lazy
//! [`ChainedPaths`], deduplicated by a [`PathCursor`].

#![allow(
    dead_code,
    reason = "the engine of task 1338 offers these indexes to the selection"
)]

pub(crate) mod reference;

use crate::content::NodeState;
use crate::content::node::PropertyValues;
use crate::index::definition::planner_definition_entries;
use crate::index::property::key_encoding::encode_key;
use crate::index::strict_boolean;
use crate::java_hash::GenericJavaHashSet;
use crate::java_number::double_to_string;
use crate::query::QueryError;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{Cursor, IndexPlan, OrderEntry, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;

use super::property::mirror::{self, MirrorQuery};
use super::property::plan::value_pattern::PlannerPattern;
use super::property::stored::{lookup_names, stored_text};
use super::property::unique::{self, UniqueQuery};
use super::property::{
    ChainedPaths, ILLEGAL_ARGUMENT_EXCEPTION, ILLEGAL_STATE_EXCEPTION, INDEX_CONTENT_NODE_NAME,
    NULL_POINTER_EXCEPTION, PathCursor, PathIterable, unreadable,
};
use super::type_registry::{TypeSet, with_null};
use reference::string_value;

/// `NodeTypeIndex.getIndexName()` — with a capital `T`, unlike the
/// `"nodetype"` an `OPTION(INDEX NAME …)` must give (QI §2.5.1).
pub(crate) const NODE_TYPE_INDEX_NAME: &str = "nodeType";

/// `NodeTypeIndexLookup.MINIMUM_COST`.
pub(crate) const MINIMUM_COST: f64 = 2.05;

/// `PropertyIndexLookup.COST_OVERHEAD`.
const COST_OVERHEAD: f64 = 2.0;

/// `PropertyIndexLookup.MAX_COST`: the `max` of every strategy count.
const MAX_COST: i32 = 100;

/// `JcrConstants.JCR_PRIMARYTYPE`.
const JCR_PRIMARY_TYPE: &str = "jcr:primaryType";

/// `JcrConstants.JCR_MIXINTYPES`.
const JCR_MIXIN_TYPES: &str = "jcr:mixinTypes";

/// `PropertyIndexEditorProvider.TYPE`: the `type` a definition must have.
const PROPERTY_INDEX_TYPE: &str = "property";

/// `IndexConstants.INDEX_NAME_OPTION`: `OPTION(INDEX NAME x)`.
const INDEX_NAME_OPTION: &str = ":indexName";

/// `IndexConstants.INDEX_TAG_OPTION`: `OPTION(INDEX TAG x)`.
const INDEX_TAG_OPTION: &str = ":indexTag";

/// The name an `OPTION(INDEX NAME …)` must give for this index.
const OPTION_INDEX_NAME: &str = "nodetype";

/// How deep `NodeTypeIndexLookup.isIndexed` may recurse before froe
/// refuses (`R-query-stack-depth`, ARCHITECTURE invariant 5, QL §13.5).
/// Oak recurses once per path element below the first while the path is
/// not indexed, one `isIndexed` frame per level, and past its thread's
/// stack throws `StackOverflowError`. Measured in the pinned image
/// (`tests/fixtures/query-exact/`, `depth-*.tsv`, a 1 MiB thread stack):
/// a fresh JVM answered 4000 levels and overflowed at 5000; `-Xint`
/// answered 4750; a JIT-warmed JVM answered 8000. froe's bound is less
/// than half the shallowest overflow, leaving room for the frames of a
/// Sling request thread below the query.
const IS_INDEXED_DEPTH_LIMIT: usize = 2000;

/// The refusal of a computation whose outcome in Java depends on its stack.
const STACK_DEPTH_RULE: &str = "R-query-stack-depth";

/// `NodeTypeIndex` (QI §2.5, QE §6.3): the selector's type sets looked up
/// in the property indexes of `jcr:primaryType` and `jcr:mixinTypes`.
pub(crate) struct NodeTypeIndex;

impl QueryIndex for NodeTypeIndex {
    fn index_name(&self) -> &'static str {
        NODE_TYPE_INDEX_NAME
    }

    fn minimum_cost(&self) -> f64 {
        MINIMUM_COST
    }

    fn plans(
        &self,
        filter: &Filter,
        _sort: &[OrderEntry],
        cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        let mut plan = IndexPlan::new(NODE_TYPE_INDEX_NAME.to_owned(), filter.clone());
        plan.simple_cost = Some(cost(filter, &cx.root)?);
        Ok(vec![plan])
    }

    fn plan_description(
        &self,
        plan: &IndexPlan,
        _cx: &QueryContext<'_>,
    ) -> Result<crate::query::model::values::JavaText, QueryError> {
        Ok(plan_text(&plan.filter))
    }

    fn cost_info(&self, plan: &IndexPlan) -> String {
        double_to_string(plan.simple_cost.unwrap_or(f64::INFINITY))
    }

    fn query<'a>(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        query(&plan.filter, &cx.root, cx.settings)
    }
}

/// `NodeTypeIndex.getCost(filter, root)`: `+∞` for a full-text or native
/// constraint, a selector matching all types, a wrong
/// `OPTION(INDEX NAME|TAG …)`, or a path no index covers; else the
/// lookups' cost at the root.
pub(crate) fn cost(filter: &Filter, root: &NodeState<'_>) -> Result<f64, QueryError> {
    if filter.full_text_constraint.is_some()
        || filter.contains_native_constraint()
        || filter.matches_all_types
        || wrong_index(filter)?
    {
        return Ok(f64::INFINITY);
    }
    if !is_indexed(root, &filter.path, filter)? {
        return Ok(f64::INFINITY);
    }
    let primary = lookup_cost(root, filter, JCR_PRIMARY_TYPE, TypeSet::PrimaryTypes)?;
    let mixin = lookup_cost(root, filter, JCR_MIXIN_TYPES, TypeSet::MixinTypes)?;
    Ok(primary + mixin)
}

/// `NodeTypeIndex.wrongIndex`: an `:indexName` restriction other than
/// `nodetype`, or, without one, any `:indexTag` (the index has no tags).
fn wrong_index(filter: &Filter) -> Result<bool, QueryError> {
    if let Some(name) = filter.property_restriction(INDEX_NAME_OPTION)
        && let Some(first) = &name.first
    {
        return Ok(string_value(name, first)? != OPTION_INDEX_NAME);
    }
    Ok(filter
        .property_restriction(INDEX_TAG_OPTION)
        .is_some_and(|tag| tag.first.is_some()))
}

/// `NodeTypeIndex.query(filter, root)`: the primary-type hits, then the
/// mixin-type hits, each path once. Without a type restriction or an index
/// it is Oak's `IllegalStateException`.
fn query<'a>(
    filter: &Filter,
    root: &NodeState<'a>,
    settings: &'a Settings,
) -> Result<Box<dyn Cursor + 'a>, QueryError> {
    if filter.matches_all_types || !is_indexed(root, &filter.path, filter)? {
        let filter_text =
            crate::query::model::values::JavaText::from_units(&filter.java_text(NO_STORE)?);
        let mut message = crate::query::model::values::JavaText::from(
            "NodeType index is used even when no index is available for filter ",
        );
        message.push_text(&filter_text);
        return Err(QueryError::new(ILLEGAL_STATE_EXCEPTION, message));
    }
    let primary = lookup_query(
        root,
        filter,
        JCR_PRIMARY_TYPE,
        TypeSet::PrimaryTypes,
        settings,
    )?;
    let mixin = lookup_query(root, filter, JCR_MIXIN_TYPES, TypeSet::MixinTypes, settings)?;
    let paths = ChainedPaths::new(vec![primary, mixin]);
    Ok(Box::new(PathCursor::new(Box::new(paths), settings)))
}

/// `NodeTypeIndex.getPlan(filter, root)` (QI §2.5.3): the path and the two
/// type sets as `AbstractCollection.toString` prints them, in the sets'
/// iteration order of the un-encoded names.
pub(crate) fn plan_text(filter: &Filter) -> crate::query::model::values::JavaText {
    let mut text = crate::query::model::values::JavaText::from("nodeType\n    path: ");
    text.push_text(&filter.path);
    text.push_str(&format!(
        "\n    primaryTypes: {}\n    mixinTypes: {}\n",
        collection_text(&filter.primary_types),
        collection_text(&filter.mixin_types)
    ));
    text
}

/// `AbstractCollection.toString()`: `[a, b]`, `[]` when empty.
fn collection_text(set: &GenericJavaHashSet<String>) -> String {
    let names: Vec<&str> = set.iter().map(String::as_str).collect();
    format!("[{}]", names.join(", "))
}

/// `NodeTypeIndexLookup.isIndexed(path, filter)` over the repository root,
/// in Oak's order.
///
/// Each level asks `PropertyIndexLookup.isIndexed` for `jcr:primaryType`
/// and, only if that answers true, for `jcr:mixinTypes`; each walks from
/// the level's start node down the remaining path, asking `getIndexNode`
/// at every node but the one *at* the path (only the start node for `/`),
/// and stops at the first definition. Failing that, the level recurses
/// from the first element's child with the rest of the path while at
/// least two elements remain. A lookup that fails from one start node
/// fails from every node below it, so once the root's level answers false
/// every level does; but a deeper level can still ask `getIndexNode` at a
/// node the root's level never asked (its primary walk stopped before
/// it), and that read can throw. So the levels are replayed in order,
/// each node's two answers kept once read. A level past
/// [`IS_INDEXED_DEPTH_LIMIT`] is refused, where Oak's stack overflows.
pub(crate) fn is_indexed(
    root: &NodeState<'_>,
    path: &crate::query::model::values::JavaText,
    filter: &Filter,
) -> Result<bool, QueryError> {
    let slash = u16::from(b'/');
    let units = path.units();
    let elements: Vec<crate::query::model::values::JavaText> = units
        .split(|&unit| unit == slash)
        .filter(|name| !name.is_empty())
        .map(crate::query::model::values::JavaText::from_units)
        .collect();
    let mut walk = IndexedWalk {
        filter,
        elements: &elements,
        nodes: vec![Some(*root)],
        answers: Vec::new(),
    };
    // `PathUtils.denotesRoot(path)`: only the start node is asked.
    let end = elements.len().max(1);
    let mut start = 0;
    loop {
        if walk.lookup(start, end, JCR_PRIMARY_TYPE)? && walk.lookup(start, end, JCR_MIXIN_TYPES)? {
            return Ok(true);
        }
        // The rest's `indexOf('/')`, its leading `/` removed: one element
        // left is the end of the recursion.
        if start + 1 >= elements.len() {
            return Ok(false);
        }
        start += 1;
        if start > IS_INDEXED_DEPTH_LIMIT {
            return Err(QueryError::refused(
                STACK_DEPTH_RULE,
                format!(
                    "NodeTypeIndexLookup.isIndexed recurses once per element of a path of {} \
                     elements no node-type index covers, past froe's bound of \
                     {IS_INDEXED_DEPTH_LIMIT} levels",
                    elements.len()
                ),
            ));
        }
    }
}

/// The nodes `isIndexed` walks — the root, then each element's child —
/// read once each, and each node's `getIndexNode` answers once asked.
struct IndexedWalk<'f, 'e, 'p> {
    filter: &'f Filter,
    elements: &'e [crate::query::model::values::JavaText],
    /// The node at each depth; `None` below a node that does not exist.
    nodes: Vec<Option<NodeState<'p>>>,
    /// Per depth: whether a definition answers `jcr:primaryType` and
    /// `jcr:mixinTypes` there, once asked.
    answers: Vec<[Option<bool>; 2]>,
}

impl<'p> IndexedWalk<'_, '_, 'p> {
    /// `PropertyIndexLookup(node at start).isIndexed(property, rest)`:
    /// `getIndexNode` at the depths `start..end`, stopping at the first
    /// definition.
    fn lookup(&mut self, start: usize, end: usize, property: &str) -> Result<bool, QueryError> {
        let slot = usize::from(property == JCR_MIXIN_TYPES);
        for depth in start..end {
            if self.answers.len() <= depth {
                self.answers.resize(depth + 1, [None, None]);
            }
            let found = if let Some(found) = self.answers[depth][slot] {
                found
            } else {
                let found = match self.node(depth)? {
                    Some(node) => {
                        index_node(&node, &self.node_path(depth), property, self.filter)?.is_some()
                    }
                    // A node that does not exist has no `oak:index`.
                    None => false,
                };
                self.answers[depth][slot] = Some(found);
                found
            };
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The node at `depth`: `getChildNode` down the path.
    fn node(&mut self, depth: usize) -> Result<Option<NodeState<'p>>, QueryError> {
        while self.nodes.len() <= depth {
            let parent = self.nodes.last().copied().flatten();
            let name = &self.elements[self.nodes.len() - 1];
            let child = match (parent, name.as_str()) {
                (Some(parent), Some(name)) => parent
                    .child_node(name)
                    .map_err(|error| unreadable(&error))?,
                _ => None,
            };
            self.nodes.push(child);
        }
        Ok(self.nodes[depth])
    }

    /// The path of the node at `depth`, which names its definitions.
    fn node_path(&self, depth: usize) -> String {
        if depth == 0 {
            "/".to_owned()
        } else {
            let names: Vec<&str> = self.elements[..depth]
                .iter()
                .filter_map(crate::java_text::JavaText::as_str)
                .collect();
            format!("/{}", names.join("/"))
        }
    }
}

/// A definition `getIndexNode` found: the node and its path.
struct Definition<'p> {
    node: NodeState<'p>,
    path: String,
}

/// `PropertyIndexLookup.getIndexNode(node, propertyName, filter)`
/// (QI §2.5.1): the `node/oak:index` children in raw stored order whose
/// single `type` reads as `property`, whose `propertyNames` contain the
/// property and which have `:index`. One with `declaringNodeTypes` is
/// returned at once when a declared type is one of the filter's supertypes
/// (never when the filter matches all types); one without is returned at
/// once when the filter matches all types, and is otherwise the fallback
/// if it is the first. `node_path` names the definition.
///
/// `type` is read with `getValue(Type.STRING)` and the two name lists with
/// `getNames`, which falls back to `getValue(Type.STRINGS)`: every value
/// through `readString`, so a `BINARY` value is its bytes as UTF-8 and an
/// external one throws ([`stored_text`], [`lookup_names`]; the image's
/// `binary/*` cases).
fn index_node<'p>(
    node: &NodeState<'p>,
    node_path: &str,
    property_name: &str,
    filter: &Filter,
) -> Result<Option<Definition<'p>>, QueryError> {
    let supertypes = (!filter.matches_all_types).then_some(&filter.supertypes);
    let mut fallback = None;
    for (name, index) in planner_definition_entries(node).map_err(|error| unreadable(&error))? {
        let type_property = index.property("type").map_err(|error| unreadable(&error))?;
        let is_property_index = match type_property.as_ref().map(|property| &property.values) {
            Some(PropertyValues::Single(value)) => {
                stored_text(&index, value)? == PROPERTY_INDEX_TYPE
            }
            Some(PropertyValues::Multiple(_)) | None => false,
        };
        if !is_property_index {
            continue;
        }
        if !lookup_names(&index, "propertyNames")?
            .iter()
            .any(|name| name == property_name)
        {
            continue;
        }
        if index
            .child_node(INDEX_CONTENT_NODE_NAME)
            .map_err(|error| unreadable(&error))?
            .is_none()
        {
            continue;
        }
        let path = if node_path == "/" {
            format!("/oak:index/{name}")
        } else {
            format!("{node_path}/oak:index/{name}")
        };
        let declaring = index
            .property("declaringNodeTypes")
            .map_err(|error| unreadable(&error))?
            .is_some();
        if declaring {
            if let Some(supertypes) = supertypes
                && lookup_names(&index, "declaringNodeTypes")?
                    .iter()
                    .any(|declared| supertypes.contains(declared))
            {
                return Ok(Some(Definition { node: index, path }));
            }
        } else if supertypes.is_none() {
            return Ok(Some(Definition { node: index, path }));
        } else if fallback.is_none() {
            fallback = Some(Definition { node: index, path });
        }
    }
    Ok(fallback)
}

/// `PropertyIndexLookup.getCost(filter, propertyName, newName(types))` at
/// `root`: `+∞` without a definition, else `2` plus the strategy's count
/// of the encoded types (`MAX_COST` 100).
fn lookup_cost(
    root: &NodeState<'_>,
    filter: &Filter,
    property_name: &str,
    types: TypeSet,
) -> Result<f64, QueryError> {
    let Some(definition) = index_node(root, "/", property_name, filter)? else {
        return Ok(f64::INFINITY);
    };
    let unique = is_unique(&definition.node)?;
    let pattern = PlannerPattern::read(&definition.node)?;
    let values = encode(filter, types, &pattern)?;
    let count = if unique {
        unique::count(
            &definition.node,
            INDEX_CONTENT_NODE_NAME,
            Some(&values),
            MAX_COST,
        )?
    } else {
        mirror::count(
            Some(filter),
            root,
            &definition.node,
            INDEX_CONTENT_NODE_NAME,
            Some(&values),
            MAX_COST,
        )?
    };
    #[allow(
        clippy::cast_precision_loss,
        reason = "Java's long-to-double widening rounds the same way"
    )]
    Ok(COST_OVERHEAD + count as f64)
}

/// `PropertyIndexLookup.query(filter, propertyName, newName(types))` at
/// `root`: the definition's one strategy over the encoded types, or Oak's
/// `IllegalArgumentException` without a definition.
fn lookup_query<'a>(
    root: &NodeState<'a>,
    filter: &Filter,
    property_name: &str,
    types: TypeSet,
    settings: &'a Settings,
) -> Result<Box<dyn PathIterable<'a> + 'a>, QueryError> {
    let Some(definition) = index_node(root, "/", property_name, filter)? else {
        return Err(QueryError::new(
            ILLEGAL_ARGUMENT_EXCEPTION,
            format!("No index for {property_name}"),
        ));
    };
    let pattern = PlannerPattern::read(&definition.node)?;
    let unique = is_unique(&definition.node)?;
    let values = encode(filter, types, &pattern)?;
    Ok(if unique {
        Box::new(UniqueQuery::new(
            &definition.node,
            INDEX_CONTENT_NODE_NAME,
            Some(values),
        )?)
    } else {
        Box::new(MirrorQuery::new(
            filter,
            &definition.node,
            INDEX_CONTENT_NODE_NAME,
            Some(values),
            settings,
        )?)
    })
}

/// `definition.getBoolean("unique")`: the unique strategy, else the
/// mirror (`Multiplexers.getStrategies` under the default mount).
fn is_unique(definition: &NodeState<'_>) -> Result<bool, QueryError> {
    let unique = definition
        .property("unique")
        .map_err(|error| unreadable(&error))?;
    Ok(strict_boolean(unique.as_ref()))
}

/// `PropertyIndexUtil.encode(newName(types), pattern)`: the types the
/// pattern admits, read in the set's order into a new `HashSet`, then
/// each encoded (`:` for the empty name, else the first 100 UTF-16 units
/// URL-encoded) into another, whose iteration order is returned.
///
/// `new ValuePattern(indexMeta)` is the property index planner's
/// [`PlannerPattern`]: a value the pattern throws on is Oak's exception —
/// the `StringIndexOutOfBoundsException` of a `\b{g}` read past the end,
/// or the `NullPointerException` of a single non-`STRING` prefix (the
/// image's `pattern/nodetype/*` cases).
///
/// **A `null` type** (a selector type without a single-`NAME`
/// `jcr:nodeTypeName`, task 1375's F7b). `ValuePattern.matches(null)` is
/// true, so the read keeps it, in the order Oak's set holds it
/// ([`with_null`]), after every other name has been tested; then
/// `encode`'s `v.isEmpty()` on it is the `NullPointerException` the image
/// shows (`tests/fixtures/query-review-1375-f7b/out/indexed.tsv`). Nothing
/// before it in that loop throws, so a query whose selector the node-type
/// index serves fails while it is costed.
fn encode(
    filter: &Filter,
    types: TypeSet,
    pattern: &PlannerPattern,
) -> Result<Vec<String>, QueryError> {
    let names = match types {
        TypeSet::PrimaryTypes => &filter.primary_types,
        TypeSet::MixinTypes => &filter.mixin_types,
        TypeSet::Supertypes => &filter.supertypes,
    };
    let mut read = GenericJavaHashSet::new();
    let mut null = false;
    for name in with_null(names, filter.null_in(types)) {
        match name {
            Some(name) => {
                let units: Vec<u16> = name.encode_utf16().collect();
                if pattern.matches(&units)? {
                    read.insert(name);
                }
            }
            None => null = true,
        }
    }
    if null {
        return Err(QueryError::new(NULL_POINTER_EXCEPTION, ENCODE_NULL_MESSAGE));
    }
    let mut encoded = GenericJavaHashSet::new();
    for name in read.iter() {
        encoded.insert(encode_key(name));
    }
    Ok(encoded.iter().cloned().collect())
}

/// The image's helpful message for `PropertyIndexUtil.encode` over a set
/// holding `null`: its loop calls `v.isEmpty()` (probed,
/// `tests/fixtures/query-review-1375-f7b/out/indexed.tsv`).
pub(crate) const ENCODE_NULL_MESSAGE: &str =
    "Cannot invoke \"String.isEmpty()\" because \"v\" is null";

#[cfg(test)]
mod tests;
