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
use crate::index::definition::planner_definition_entries;
use crate::index::property::key_encoding::encode_key;
use crate::index::value_pattern::ValuePattern;
use crate::index::{IndexError, converting_strings, strict_boolean};
use crate::java_hash::GenericJavaHashSet;
use crate::java_number::double_to_string;
use crate::query::QueryError;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{Cursor, IndexPlan, OrderEntry, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::regex::RegexError;

use super::property::mirror::{self, MirrorQuery};
use super::property::unique::{self, UniqueQuery};
use super::property::{
    ChainedPaths, ILLEGAL_ARGUMENT_EXCEPTION, ILLEGAL_STATE_EXCEPTION, INDEX_CONTENT_NODE_NAME,
    PathCursor, PathIterable, unreadable,
};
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
/// refuses (`R-query-stack-depth`, ARCHITECTURE invariant 5). Oak recurses
/// once per path element below the first while the path is not indexed,
/// so a path deep enough overflows the image JVM's stack; each frame is
/// small, and this bound is far below any depth that overflows a 1 MiB
/// stack (QL §13.5). Owner of the exact overflow depth: 1318's probes, for
/// 1375's review.
const IS_INDEXED_DEPTH_LIMIT: usize = 1000;

/// `java.util.regex.PatternSyntaxException`.
const PATTERN_SYNTAX_EXCEPTION: &str = "java.util.regex.PatternSyntaxException";

/// `java.lang.ArrayIndexOutOfBoundsException`.
const ARRAY_INDEX_OUT_OF_BOUNDS_EXCEPTION: &str = "java.lang.ArrayIndexOutOfBoundsException";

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
    ) -> Result<String, QueryError> {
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
    let primary = lookup_cost(root, filter, JCR_PRIMARY_TYPE, &filter.primary_types)?;
    let mixin = lookup_cost(root, filter, JCR_MIXIN_TYPES, &filter.mixin_types)?;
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
        let filter_text = filter.to_java_string(NO_STORE)?;
        return Err(QueryError::new(
            ILLEGAL_STATE_EXCEPTION,
            format!(
                "NodeType index is used even when no index is available for filter {filter_text}"
            ),
        ));
    }
    let primary = lookup_query(
        root,
        filter,
        JCR_PRIMARY_TYPE,
        &filter.primary_types,
        settings,
    )?;
    let mixin = lookup_query(root, filter, JCR_MIXIN_TYPES, &filter.mixin_types, settings)?;
    let paths = ChainedPaths::new(vec![primary, mixin]);
    Ok(Box::new(PathCursor::new(Box::new(paths), settings)))
}

/// `NodeTypeIndex.getPlan(filter, root)` (QI §2.5.3): the path and the two
/// type sets as `AbstractCollection.toString` prints them, in the sets'
/// iteration order of the un-encoded names.
pub(crate) fn plan_text(filter: &Filter) -> String {
    format!(
        "nodeType\n    path: {}\n    primaryTypes: {}\n    mixinTypes: {}\n",
        filter.path,
        collection_text(&filter.primary_types),
        collection_text(&filter.mixin_types)
    )
}

/// `AbstractCollection.toString()`: `[a, b]`, `[]` when empty.
fn collection_text(set: &GenericJavaHashSet<String>) -> String {
    let names: Vec<&str> = set.iter().map(String::as_str).collect();
    format!("[{}]", names.join(", "))
}

/// `NodeTypeIndexLookup.isIndexed(path, filter)` over the repository root.
///
/// Oak asks `PropertyIndexLookup.isIndexed` for both properties, each
/// walking from the start node down the path and checking every node but
/// the one *at* the path (only the start node for `/`); failing that, it
/// recurses from the first element's child with the rest of the path while
/// at least two elements remain. A lookup that fails from one start node
/// fails from every node below it, so the recursion answers `false` all the
/// way down, and the whole answer is whether each property has a definition
/// at some node of that walk from the root — which is what this computes,
/// in one pass. Oak's recursion depth is refused past
/// [`IS_INDEXED_DEPTH_LIMIT`].
fn is_indexed(root: &NodeState<'_>, path: &str, filter: &Filter) -> Result<bool, QueryError> {
    let elements: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
    // The root, then each node down to the parent of the path's node.
    let mut steps = elements.iter().take(elements.len().saturating_sub(1));
    let (mut primary, mut mixin) = (false, false);
    let mut node = Some(*root);
    let mut node_path = "/".to_owned();
    while let Some(current) = node {
        primary = primary || index_node(&current, &node_path, JCR_PRIMARY_TYPE, filter)?.is_some();
        mixin = mixin || index_node(&current, &node_path, JCR_MIXIN_TYPES, filter)?.is_some();
        if primary && mixin {
            return Ok(true);
        }
        let Some(name) = steps.next() else {
            break;
        };
        node = current
            .child_node(name)
            .map_err(|error| unreadable(&error))?;
        if node_path != "/" {
            node_path.push('/');
        }
        node_path.push_str(name);
    }
    if elements.len().saturating_sub(1) > IS_INDEXED_DEPTH_LIMIT {
        return Err(QueryError::refused(
            STACK_DEPTH_RULE,
            format!(
                "NodeTypeIndexLookup.isIndexed recurses once per element of a path of {} \
                 elements no node-type index covers, past froe's bound of \
                 {IS_INDEXED_DEPTH_LIMIT}",
                elements.len()
            ),
        ));
    }
    Ok(false)
}

/// A definition `getIndexNode` found: the node and its path, for the
/// messages of its value pattern's errors.
struct Definition<'p> {
    node: NodeState<'p>,
    path: String,
}

/// `PropertyIndexLookup.getIndexNode(node, propertyName, filter)`
/// (QI §2.5.1): the `node/oak:index` children in raw stored order whose
/// single `type` reads as `property`, whose `propertyNames` (converting)
/// contain the property and which have `:index`. One with
/// `declaringNodeTypes` is returned at once when a declared type is one of
/// the filter's supertypes (never when the filter matches all types); one
/// without is returned at once when the filter matches all types, and is
/// otherwise the fallback if it is the first. `node_path` names the
/// definition in the messages of its value pattern's errors.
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
        let is_property_index =
            type_property
                .as_ref()
                .is_some_and(|property| match &property.values {
                    crate::content::node::PropertyValues::Single(value) => {
                        value.as_text().as_deref() == Some(PROPERTY_INDEX_TYPE)
                    }
                    crate::content::node::PropertyValues::Multiple(_) => false,
                });
        if !is_property_index {
            continue;
        }
        let property_names = index
            .property("propertyNames")
            .map_err(|error| unreadable(&error))?;
        if !converting_strings(property_names.as_ref())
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
            .map_err(|error| unreadable(&error))?;
        if let Some(declaring) = declaring {
            if let Some(supertypes) = supertypes
                && converting_strings(Some(&declaring))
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
    types: &GenericJavaHashSet<String>,
) -> Result<f64, QueryError> {
    let Some(definition) = index_node(root, "/", property_name, filter)? else {
        return Ok(f64::INFINITY);
    };
    let unique = is_unique(&definition.node)?;
    let pattern = value_pattern(&definition)?;
    let values = encode(types, &pattern, &definition.path)?;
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
    types: &GenericJavaHashSet<String>,
    settings: &'a Settings,
) -> Result<Box<dyn PathIterable<'a> + 'a>, QueryError> {
    let Some(definition) = index_node(root, "/", property_name, filter)? else {
        return Err(QueryError::new(
            ILLEGAL_ARGUMENT_EXCEPTION,
            format!("No index for {property_name}"),
        ));
    };
    let pattern = value_pattern(&definition)?;
    let unique = is_unique(&definition.node)?;
    let values = encode(types, &pattern, &definition.path)?;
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

/// `new ValuePattern(indexMeta)`, whose constructor compiles the regular
/// expression and throws where it does not compile.
fn value_pattern(definition: &Definition<'_>) -> Result<ValuePattern, QueryError> {
    let pattern = ValuePattern::from_definition_for_query(&definition.node, &definition.path)
        .map_err(|error| pattern_failure(&error))?;
    if let Some(error) = pattern.compile_error() {
        return Err(compile_failure(error));
    }
    Ok(pattern)
}

/// `PropertyIndexUtil.encode(newName(types), pattern)`: the types the
/// pattern admits, read in the set's order into a new `HashSet`, then
/// each encoded (`:` for the empty name, else the first 100 UTF-16 units
/// URL-encoded) into another, whose iteration order is returned.
fn encode(
    types: &GenericJavaHashSet<String>,
    pattern: &ValuePattern,
    definition_path: &str,
) -> Result<Vec<String>, QueryError> {
    let mut read = GenericJavaHashSet::new();
    for name in types.iter() {
        if pattern
            .matches(name, definition_path)
            .map_err(|error| pattern_failure(&error))?
        {
            read.insert(name.clone());
        }
    }
    let mut encoded = GenericJavaHashSet::new();
    for name in read.iter() {
        encoded.insert(encode_key(name));
    }
    Ok(encoded.iter().cloned().collect())
}

/// What `ValuePattern`'s constructor throws for a regular expression that
/// does not compile (QI §2.2.3).
fn compile_failure(error: &RegexError) -> QueryError {
    match error {
        RegexError::Syntax(syntax) => QueryError::new(PATTERN_SYNTAX_EXCEPTION, syntax.to_string()),
        RegexError::IndexOutOfBounds(read) => {
            QueryError::new(ARRAY_INDEX_OUT_OF_BOUNDS_EXCEPTION, read.string_message())
        }
        RegexError::TooComplex(_) => QueryError::refused(STACK_DEPTH_RULE, error.to_string()),
        RegexError::Exception(exception) => {
            QueryError::new(exception.class_name(), exception.message())
        }
    }
}

/// A failure reading or applying a definition's value pattern: a match
/// past froe's regular-expression bounds is the stack-depth refusal; a
/// definition Oak itself cannot read (a single non-`STRING` prefix, which
/// Oak holds as `null` and fails on) is refused as unreadable.
fn pattern_failure(error: &IndexError) -> QueryError {
    match error {
        IndexError::ValuePatternFailed { .. } => {
            QueryError::refused(STACK_DEPTH_RULE, error.to_string())
        }
        other => unreadable(other),
    }
}

#[cfg(test)]
mod tests {
    //! QI §8.1 #15–#16 and QE §14 #5–#6 over stores shaped as Oak writes
    //! the node-type index. Every expected `HashSet` order was worked out
    //! from `String.hashCode` outside froe (a table of 16 slots doubling
    //! past three quarters full, insertion order within a slot), and agrees
    //! with task 1328's registry tests for the same sets.

    use super::{IS_INDEXED_DEPTH_LIMIT, cost, plan_text, query};
    use crate::content::NodeState;
    use crate::content::property::PropertyType as StoredType;
    use crate::java_hash::GenericJavaHashSet;
    use crate::query::QueryError;
    use crate::query::indexes::property::test_support::{at, depth_first, mirror_key, with_root};
    use crate::query::model::ast::{Operator, QueryOptions, Selector};
    use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::NO_STORE;
    use crate::query::model::values::{PropertyType, PropertyValue, Value};
    use crate::writer::content_edit::fixture::Node;

    /// `mix:referenceable`'s fourteen stored primary subtypes, in the
    /// order task 1328 stores them.
    const REFERENCEABLE_PRIMARIES: &str = "nt:resource nt:frozenNode rep:Authorizable rep:User \
        rep:Group rep:SystemUser rep:Token rep:Members nt:versionHistory nt:version oak:Resource \
        rep:AuthorizableFolder sling:VanityPath nt:linkedFile";

    fn set(names: &[&str]) -> GenericJavaHashSet<String> {
        let mut set = GenericJavaHashSet::new();
        for name in names {
            set.insert((*name).to_owned());
        }
        set
    }

    /// A selector's filter with the `SelectorImpl` constructor's sets: the
    /// stored names, then the type itself.
    fn selector(name: &str, supertypes: &[&str], primaries: &[&str], mixins: &[&str]) -> Filter {
        let selector = Selector {
            node_type: name.to_owned(),
            node_type_name: name.to_owned(),
            selector_name: name.to_owned(),
            matches_all_types: name == "nt:base",
            supertypes: set(supertypes),
            primary_types: set(primaries),
            mixin_types: set(mixins),
        };
        Filter::new(&selector, String::new(), QueryOptions::default())
    }

    /// `[nt:folder]`: QI §8.1 #16.
    fn folder() -> Filter {
        selector(
            "nt:folder",
            &["nt:hierarchyNode", "mix:created", "nt:base", "nt:folder"],
            &["sling:Folder", "sling:OrderedFolder", "nt:folder"],
            &[],
        )
    }

    /// `[mix:referenceable]`: QE §14 #6.
    fn referenceable() -> Filter {
        selector(
            "mix:referenceable",
            &["mix:referenceable"],
            &REFERENCEABLE_PRIMARIES.split(' ').collect::<Vec<_>>(),
            &["mix:versionable", "qe:Tagged", "mix:referenceable"],
        )
    }

    fn descendants(mut filter: Filter, path: &str) -> Filter {
        filter.restrict_path(Some(path), PathRestriction::AllChildren);
        filter
    }

    /// The `:index` of a node-type index: one mirror for both properties.
    fn content() -> Node {
        let keys: [(&str, &[&str]); 7] = [
            ("nt%3Afolder", &["content/qe/f1", "content/qe/f1/f2"]),
            ("sling%3AFolder", &["content/qe/t/b", "content/x/s"]),
            ("sling%3AOrderedFolder", &["content/qe/o"]),
            ("nt%3Aunstructured", &["content/qe/t", "content/qe/t/a"]),
            ("nt%3Aresource", &["content/qe/r/res"]),
            (
                "mix%3Areferenceable",
                &["content/qe/r/target", "content/qe/r/res"],
            ),
            ("qe%3ATagged", &["content/qe/r/tagged"]),
        ];
        keys.into_iter()
            .fold(Node::default(), |index, (key, paths)| {
                index.child(key, mirror_key(paths))
            })
    }

    fn definition(build: impl FnOnce(Node) -> Node) -> Node {
        build(
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["jcr:primaryType", "jcr:mixinTypes"]),
        )
    }

    fn store(definitions: Vec<(&str, Node)>) -> Node {
        let oak_index = definitions.into_iter().fold(
            Node::typed("nt:unstructured"),
            |node, (name, definition)| node.child(name, definition),
        );
        Node::default().child("oak:index", oak_index)
    }

    fn standard() -> Node {
        store(vec![(
            "nodetype",
            definition(|node| node.child(":index", content())),
        )])
    }

    fn rows(root: &NodeState<'_>, filter: &Filter) -> Result<Vec<String>, QueryError> {
        let settings = Settings::IMAGE;
        let mut cursor = query(filter, root, &settings)?;
        let mut rows = Vec::new();
        while let Some(row) = cursor.next_row()? {
            rows.push(row.path);
        }
        Ok(rows)
    }

    /// The paths under `key` of the `nodetype` definition, in Oak's order
    /// within one key, worked out independently of the walk; none for a
    /// key the index does not hold.
    fn key_rows(root: &NodeState<'_>, key: &str) -> Vec<String> {
        let index = at(root, "oak:index/nodetype/:index");
        let mut paths = Vec::new();
        if let Some(key) = index.child_node(key).expect("readable") {
            depth_first(&key, "", &mut paths);
        }
        paths
    }

    /// The rows of `keys` read in the order given, each path once.
    fn keys_rows(root: &NodeState<'_>, keys: &[&str]) -> Vec<String> {
        let mut rows: Vec<String> = Vec::new();
        for key in keys {
            for path in key_rows(root, key) {
                if !rows.contains(&path) {
                    rows.push(path);
                }
            }
        }
        rows
    }

    /// QI §8.1 #16, QE §14 #5: the encoded set iterates `nt%3Afolder`,
    /// `sling%3AFolder`, `sling%3AOrderedFolder`; the mirror reads the keys
    /// in reverse; the plan prints the un-encoded set.
    #[test]
    fn a_folder_selector_reads_its_type_keys_in_reverse_set_order() {
        with_root(&standard(), |root| {
            let filter = folder();
            let expected = keys_rows(
                root,
                &["sling%3AOrderedFolder", "sling%3AFolder", "nt%3Afolder"],
            );
            assert_eq!(rows(root, &filter).expect("rows"), expected);
            assert_eq!(
                plan_text(&filter),
                "nodeType\n    path: /\n    primaryTypes: [nt:folder, sling:Folder, \
                 sling:OrderedFolder]\n    mixinTypes: []\n"
            );
            // 2 + the five hits under the three keys, and 2 for no mixins.
            assert_eq!(
                cost(&filter, root).expect("cost").to_bits(),
                9.0f64.to_bits()
            );

            let below = descendants(folder(), "/content/qe");
            let expected: Vec<String> = expected
                .into_iter()
                .filter(|path| path.starts_with("/content/qe/"))
                .collect();
            assert_eq!(rows(root, &below).expect("rows"), expected);
            assert!(plan_text(&below).contains("    path: /content/qe\n"));
        });
    }

    /// QE §14 #6, QI §8.1 #16: a mixin selector's primary types, then its
    /// mixin types; a node found under both appears once, at its first
    /// (primary) position.
    #[test]
    fn a_mixin_selector_reads_primaries_first_and_keeps_each_path_once() {
        with_root(&standard(), |root| {
            let filter = referenceable();
            let expected = keys_rows(
                root,
                &[
                    "nt%3Aresource",
                    "mix%3Aversionable",
                    "qe%3ATagged",
                    "mix%3Areferenceable",
                ],
            );
            assert_eq!(expected[0], "/content/qe/r/res");
            assert_eq!(expected.len(), 3);
            assert_eq!(rows(root, &filter).expect("rows"), expected);
            assert_eq!(
                plan_text(&filter),
                "nodeType\n    path: /\n    primaryTypes: [rep:Group, nt:versionHistory, \
                 oak:Resource, nt:linkedFile, rep:Token, nt:version, rep:Members, \
                 rep:AuthorizableFolder, sling:VanityPath, rep:SystemUser, nt:frozenNode, \
                 nt:resource, rep:User, rep:Authorizable]\n    mixinTypes: [qe:Tagged, \
                 mix:versionable, mix:referenceable]\n"
            );
            // Primary: 2 + 1 hit; mixin: 2 + 1 + 2 hits.
            assert_eq!(
                cost(&filter, root).expect("cost").to_bits(),
                8.0f64.to_bits()
            );
        });
    }

    fn infinite(filter: &Filter, root: &NodeState<'_>) -> bool {
        cost(filter, root).expect("cost").is_infinite()
    }

    fn option(filter: &mut Filter, name: &str, value: &str) {
        let value = PropertyValue::single(PropertyType::String, Value::String(value.to_owned()));
        filter
            .restrict_property(name, Operator::Equal, Some(value), None, NO_STORE)
            .expect("restricted");
    }

    /// QI §2.5.1: the gates, and `OPTION(INDEX NAME nodetype)` in lower
    /// case, which also overrides a tag.
    #[test]
    fn the_cost_gates_follow_node_type_index_get_cost() {
        with_root(&standard(), |root| {
            assert!(infinite(&selector("nt:base", &[], &[], &[]), root));
            let mut native = folder();
            native.property_restrictions.put(
                "native*lucene".to_owned(),
                PropertyRestriction::new("native*lucene".to_owned()),
            );
            assert!(infinite(&native, root));
            for (name, value, expected) in [
                (":indexName", "nodetype", false),
                (":indexName", "nodeType", true),
                (":indexTag", "x", true),
            ] {
                let mut filter = folder();
                option(&mut filter, name, value);
                assert_eq!(infinite(&filter, root), expected, "{name} = {value}");
            }
            let mut both = folder();
            option(&mut both, ":indexName", "nodetype");
            option(&mut both, ":indexTag", "x");
            assert!(!infinite(&both, root));
        });
    }

    /// QI §8.1 #15: a disabled node-type index is no index; executing it
    /// anyway is Oak's `IllegalStateException`.
    #[test]
    fn a_disabled_node_type_index_declines() {
        let disabled = store(vec![(
            "nodetype",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "disabled")
                .names("propertyNames", &["jcr:primaryType", "jcr:mixinTypes"])
                .child(":index", content()),
        )]);
        with_root(&disabled, |root| {
            let filter = folder();
            assert!(infinite(&filter, root));
            let error = rows(root, &filter).expect_err("no index");
            assert_eq!(error.java_class, "java.lang.IllegalStateException");
            let text = filter.to_java_string(NO_STORE).expect("text");
            assert_eq!(
                error.message,
                format!("NodeType index is used even when no index is available for filter {text}")
            );
        });
    }

    /// QI §2.5.1 `getIndexNode`: a definition declaring one of the
    /// selector's supertypes wins at once, wherever it is stored; one
    /// without `declaringNodeTypes` is the fallback; a declaring one that
    /// does not match is never used.
    #[test]
    fn declaring_node_types_choose_the_definition() {
        let plain_content = Node::default()
            .child("nt%3Afolder", mirror_key(&["content/plain"]))
            .child("mix%3Areferenceable", mirror_key(&["content/plain/r"]));
        let typed_content = Node::default()
            .child("nt%3Afolder", mirror_key(&["content/typed"]))
            .child("mix%3Areferenceable", mirror_key(&["content/typed/r"]));
        let both = store(vec![
            (
                "plain",
                definition(|node| node.child(":index", plain_content.clone())),
            ),
            (
                "typed",
                definition(|node| {
                    node.names("declaringNodeTypes", &["nt:folder"])
                        .child(":index", typed_content.clone())
                }),
            ),
        ]);
        with_root(&both, |root| {
            assert_eq!(rows(root, &folder()).expect("rows"), ["/content/typed"]);
            assert_eq!(
                rows(root, &referenceable()).expect("rows"),
                ["/content/plain/r"]
            );
        });
        let typed_only = store(vec![(
            "typed",
            definition(|node| {
                node.names("declaringNodeTypes", &["nt:folder"])
                    .child(":index", typed_content)
            }),
        )]);
        with_root(&typed_only, |root| {
            assert!(!infinite(&folder(), root));
            assert!(infinite(&referenceable(), root));
        });
    }

    /// QI §2.8 and task 1303's note: of two definitions alike, the first in
    /// `/oak:index`'s raw stored order answers.
    #[test]
    fn the_first_definition_in_raw_stored_order_answers() {
        let names = ["zeta", "alpha", "mid", "b"];
        let definitions = names
            .iter()
            .map(|name| {
                let path = format!("content/{name}");
                let key = mirror_key(&[path.as_str()]);
                let content = Node::default().child("nt%3Afolder", key);
                (*name, definition(|node| node.child(":index", content)))
            })
            .collect();
        with_root(&store(definitions), |root| {
            let first = at(root, "oak:index")
                .child_node_entries()
                .expect("readable")
                .into_iter()
                .next()
                .expect("a definition")
                .0;
            assert_eq!(
                rows(root, &folder()).expect("rows"),
                [format!("/content/{first}")]
            );
        });
    }

    /// QI §2.5.1 `isIndexed`: an index below an ancestor of the path makes
    /// the path indexed, but the cost is taken at the root only; each
    /// property may be found at a different level.
    #[test]
    fn an_index_below_the_root_is_found_but_not_costed() {
        let nested = Node::default().child(
            "content",
            store(vec![(
                "nodetype",
                definition(|node| node.child(":index", content())),
            )]),
        );
        with_root(&nested, |root| {
            assert!(infinite(&descendants(folder(), "/content/qe"), root));
            let error = rows(root, &descendants(folder(), "/content/qe")).expect_err("no index");
            assert_eq!(error.java_class, "java.lang.IllegalArgumentException");
            assert_eq!(error.message, "No index for jcr:primaryType");
            // The node at the path itself is never checked.
            let error = rows(root, &descendants(folder(), "/content")).expect_err("not indexed");
            assert_eq!(error.java_class, "java.lang.IllegalStateException");
        });
        let split = store(vec![(
            "primary",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["jcr:primaryType"])
                .child(":index", content()),
        )])
        .child(
            "content",
            store(vec![(
                "mixin",
                Node::typed("oak:QueryIndexDefinition")
                    .string("type", "property")
                    .names("propertyNames", &["jcr:mixinTypes"])
                    .child(":index", content()),
            )]),
        );
        with_root(&split, |root| {
            let filter = descendants(folder(), "/content/qe");
            assert!(super::is_indexed(root, &filter.path, &filter).expect("indexed"));
            // The mixin half has no definition at the root.
            assert!(infinite(&filter, root));
        });
    }

    /// Oak recurses once per path element while the path is not indexed;
    /// froe refuses past its bound rather than answer where Oak's stack
    /// may overflow.
    #[test]
    fn the_is_indexed_recursion_is_bounded() {
        with_root(&Node::default(), |root| {
            let path = |elements: usize| "/a".repeat(elements);
            let filter = folder();
            let shallow = path(IS_INDEXED_DEPTH_LIMIT + 1);
            assert!(!super::is_indexed(root, &shallow, &filter).expect("answered"));
            let deep = path(IS_INDEXED_DEPTH_LIMIT + 2);
            let error = super::is_indexed(root, &deep, &filter).expect_err("refused");
            assert_eq!(error.refusal, Some("R-query-stack-depth"));
        });
    }

    /// QI §2.4: a unique definition answers its keys in forward set order
    /// and counts one per key.
    #[test]
    fn a_unique_node_type_index_reads_keys_in_set_order() {
        let entry = |path: &str| Node::default().multiple("entry", StoredType::String, &[path]);
        let content = Node::default()
            .child("nt%3Afolder", entry("/content/u/folder"))
            .child("sling%3AFolder", entry("/content/u/sling"))
            .child("sling%3AOrderedFolder", entry("/content/u/ordered"));
        let unique = store(vec![(
            "nodetype",
            definition(|node| node.boolean("unique", true).child(":index", content)),
        )]);
        with_root(&unique, |root| {
            assert_eq!(
                rows(root, &folder()).expect("rows"),
                [
                    "/content/u/folder",
                    "/content/u/sling",
                    "/content/u/ordered"
                ]
            );
            assert_eq!(
                cost(&folder(), root).expect("cost").to_bits(),
                7.0f64.to_bits()
            );
        });
    }

    /// QI §2.5.1: the definition's value pattern filters the un-encoded
    /// names; one that does not compile is the constructor's exception.
    #[test]
    fn the_value_pattern_filters_the_type_names() {
        let excluding = store(vec![(
            "nodetype",
            definition(|node| {
                node.multiple("valueExcludedPrefixes", StoredType::String, &["sling:"])
                    .child(":index", content())
            }),
        )]);
        with_root(&excluding, |root| {
            let expected = keys_rows(root, &["nt%3Afolder"]);
            assert_eq!(rows(root, &folder()).expect("rows"), expected);
            assert_eq!(
                cost(&folder(), root).expect("cost").to_bits(),
                6.0f64.to_bits()
            );
        });
        let broken = store(vec![(
            "nodetype",
            definition(|node| node.string("valuePattern", "(").child(":index", content())),
        )]);
        with_root(&broken, |root| {
            let error = cost(&folder(), root).expect_err("does not compile");
            assert_eq!(error.java_class, "java.util.regex.PatternSyntaxException");
            assert!(
                error.message.starts_with("Unclosed group"),
                "{}",
                error.message
            );
        });
    }
}
