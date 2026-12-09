//! Node aggregates — the `aggregates/<type>` children — and the
//! `Aggregate.Matcher` state machine that walks a rule's combined
//! aggregate.
//!
//! `docs/analysis/lucene-oak-documents.md` §4, from `oak-search`'s
//! `Aggregate.java` and `IndexDefinition.collectAggregates` (1.90.0).
//!
//! An include declares a `path` of `/`-separated steps, each `*` or a
//! literal child name. **There is no double-star step**: a non-`*` element
//! is compared literally, `maxDepth` is the number of steps, and
//! `primaryType` is enforced on the last step alone — against the node's
//! primary type **or any of its mixins** (`Aggregate.matchingType`) — which
//! is what Jackrabbit 2 did before it.
//!
//! The same matcher serves the document maker's `collectAggregates` and
//! the synchronous editor's `getMatcherState`: one matcher per include of
//! the rule's combined aggregate (its relative property definitions, then
//! the node aggregate declared under the type the rule applied through),
//! stepped child by child; a node include that ends hands down the matched
//! node's own type's aggregate, as long as the **root** aggregate's
//! recursion limit allows. The root aggregate is the combined one, which
//! `IndexingRule.combine` builds with the two-argument constructor — so
//! that limit is always [`DEFAULT_REAGGREGATION_LIMIT`], and a stored
//! `reaggregateLimit` bounds nothing — though it is still converted, and a
//! value Oak cannot convert fails the definition ([`Aggregate::read`]).

use crate::content::node::NodeState;
use crate::index::lucene::documents::config_util::Reader;
use crate::index::lucene::documents::relative_includes::{
    MIXIN_TYPES, PRIMARY_TYPE, RelativeInclude,
};
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::{
    IndexError, IndexResult, children_in_tree_order, converting_strings, strict_string,
};

/// `Aggregate.MATCH_ALL`.
pub const MATCH_ALL: &str = "*";

/// `Aggregate.RECURSIVE_AGGREGATION_LIMIT_DEFAULT`, which is the limit of
/// every aggregate a matcher is rooted in.
pub const DEFAULT_REAGGREGATION_LIMIT: i64 = 5;

/// One `Aggregate.NodeInclude`: a child of `aggregates/<type>` carrying a
/// `STRING` `path`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Include {
    /// The child node's own name, which Oak does not consult.
    pub node_name: String,
    /// `path`, split into steps.
    pub elements: Vec<String>,
    /// `primaryType`, enforced on the last step only.
    pub primary_type: Option<String>,
    /// `relativeNode`, which writes a matched node's text to
    /// `fullnode:<matched path>` as well as to `:fulltext`.
    pub relative_node: bool,
}

impl Include {
    /// `Aggregate.Include.maxDepth`.
    #[must_use]
    pub fn maximum_depth(&self) -> usize {
        self.elements.len()
    }
}

/// One node type's aggregate, which is the set of its includes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Aggregate {
    /// The node type the aggregate is declared under.
    pub node_type_name: String,
    /// The includes, in stored order.
    pub includes: Vec<Include>,
    /// `reaggregateLimit` as stored. Oak reads it into the per-type
    /// aggregate, but every matcher is rooted in a rule's **combined**
    /// aggregate, whose limit is the default; so nothing consults it.
    pub reaggregation_limit: i64,
}

/// The aggregate of a type no `aggregates` child names.
pub static EMPTY_AGGREGATE: Aggregate = Aggregate {
    node_type_name: String::new(),
    includes: Vec::new(),
    reaggregation_limit: DEFAULT_REAGGREGATION_LIMIT,
};

impl Aggregate {
    /// `Aggregate.hasNodeAggregates`, which is half of what selects
    /// `oakCodec`.
    #[must_use]
    pub fn has_node_aggregates(&self) -> bool {
        !self.includes.is_empty()
    }

    /// Reads one `aggregates/<type>` child as `collectAggregates` does:
    /// **every** child is an include, whatever its name, and one whose
    /// `path` is not a `STRING` (`NodeState.getString`) is skipped with
    /// Oak's warning.
    ///
    /// ```java
    /// for (ChildNodeEntry include : cne.getNodeState().getChildNodeEntries()) {
    ///     String primaryType = is.getString(AGG_PRIMARY_TYPE);
    ///     String path = is.getString(AGG_PATH);
    ///     boolean relativeNode = getOptionalValue(is, AGG_RELATIVE_NODE, false);
    ///     if (path == null) { log.warn(…); continue; }
    ///     includes.add(new Aggregate.NodeInclude(this, primaryType, path, relativeNode));
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Propagates a read of the aggregate's children.
    pub fn read(
        node_type_name: &str,
        node: &NodeState<'_>,
        definition_path: &str,
    ) -> IndexResult<Self> {
        // `collectAggregates` reads both settings through `ConfigUtil`,
        // inside `IndexDefinition`'s constructor.
        let reader = Reader::constructor(definition_path);
        let reaggregation_limit = i64::from(reader.int(node, "reaggregateLimit", 5)?);
        let mut includes = Vec::new();
        for (name, child) in children_in_tree_order(node)? {
            let Some(path) = strict_string(child.property("path")?.as_ref()).map(str::to_owned)
            else {
                continue;
            };
            includes.push(Include {
                node_name: name,
                elements: path
                    .split('/')
                    .filter(|element| !element.is_empty())
                    .map(str::to_owned)
                    .collect(),
                primary_type: strict_string(child.property("primaryType")?.as_ref())
                    .map(str::to_owned),
                relative_node: reader.boolean(&child, "relativeNode", false)?,
            });
        }
        Ok(Self {
            node_type_name: node_type_name.to_owned(),
            includes,
            reaggregation_limit,
        })
    }
}

/// Reads every `aggregates/<type>` child of a definition.
///
/// # Errors
///
/// Propagates the child reads.
pub fn read_aggregates(
    definition: &NodeState<'_>,
    definition_path: &str,
) -> IndexResult<Vec<Aggregate>> {
    let Some(aggregates) = definition.child_node("aggregates")? else {
        return Ok(Vec::new());
    };
    let mut produced = Vec::new();
    for (name, child) in children_in_tree_order(&aggregates)? {
        produced.push(Aggregate::read(&name, &child, definition_path)?);
    }
    Ok(produced)
}

/// The aggregate declared for a node type, by name exactly
/// (`IndexDefinition.getAggregate`), or the empty one.
#[must_use]
pub fn for_node_type<'aggregates>(
    aggregates: &'aggregates [Aggregate],
    node_type_name: &str,
) -> &'aggregates Aggregate {
    aggregates
        .iter()
        .find(|aggregate| aggregate.node_type_name == node_type_name)
        .unwrap_or(&EMPTY_AGGREGATE)
}

/// `ConfigUtil.getPrimaryTypeName`: the converted value, `nt:base` when
/// absent.
///
/// # Errors
///
/// Propagates the property read.
pub fn primary_type_of(node: &NodeState<'_>) -> IndexResult<String> {
    Ok(converting_strings(node.property(PRIMARY_TYPE)?.as_ref())
        .into_iter()
        .next()
        .unwrap_or_else(|| "nt:base".to_owned()))
}

/// `Aggregate.matchingType`: the primary type or a mixin, by name.
///
/// # Errors
///
/// Propagates the property reads.
pub fn matching_type(type_name: &str, node: &NodeState<'_>) -> IndexResult<bool> {
    if primary_type_of(node)? == type_name {
        return Ok(true);
    }
    Ok(converting_strings(node.property(MIXIN_TYPES)?.as_ref())
        .iter()
        .any(|mixin| mixin == type_name))
}

/// `NodeInclude.getAggregate`: the definition's aggregate for the matched
/// node's primary type, else for the first mixin that has one.
///
/// # Errors
///
/// Propagates the property reads.
pub fn own_aggregate<'rules>(
    rules: &'rules IndexingRules,
    node: &NodeState<'_>,
) -> IndexResult<Option<&'rules Aggregate>> {
    let primary = primary_type_of(node)?;
    let mixins = converting_strings(node.property(MIXIN_TYPES)?.as_ref());
    for name in std::iter::once(primary).chain(mixins) {
        if let Some(aggregate) = rules
            .aggregates
            .iter()
            .find(|aggregate| aggregate.node_type_name == name)
        {
            return Ok(Some(aggregate));
        }
    }
    Ok(None)
}

/// One include a matcher walks.
#[derive(Clone, Copy, Debug)]
pub enum Included<'rules> {
    /// An `Aggregate.PropertyInclude` (or `FunctionInclude`).
    Property(&'rules RelativeInclude),
    /// An `Aggregate.NodeInclude`.
    Node(&'rules Include),
}

impl<'rules> Included<'rules> {
    /// `Include.elements`.
    #[must_use]
    pub fn elements(&self) -> &'rules [String] {
        match self {
            Included::Property(include) => &include.elements,
            Included::Node(include) => &include.elements,
        }
    }
}

/// One `Aggregate.Matcher` in the `CONTINUE` or `MATCH_FOUND` state; a
/// `FAIL` is the absence of one.
#[derive(Clone, Debug)]
pub struct Matcher<'rules> {
    include: Included<'rules>,
    /// `rootState.rootInclude`: the include of the root matcher this one
    /// descends from, whose `relativeNode` decides the `fullnode:` field.
    root_include: Included<'rules>,
    depth: usize,
    found: bool,
    /// `currentPath`, relative to the root.
    path: Option<String>,
    /// `aggregateStack`: the matched paths each re-aggregation started at.
    stack: Vec<String>,
}

impl<'rules> Matcher<'rules> {
    /// `new Matcher(aggregate, include, root)`.
    #[must_use]
    pub const fn new(include: Included<'rules>) -> Self {
        Self {
            include,
            root_include: include,
            depth: 0,
            found: false,
            path: None,
            stack: Vec::new(),
        }
    }

    /// The include being walked.
    #[must_use]
    pub const fn include(&self) -> Included<'rules> {
        self.include
    }

    /// The root matcher's include.
    #[must_use]
    pub const fn root_include(&self) -> Included<'rules> {
        self.root_include
    }

    /// Whether the step that produced this matcher ended its include.
    #[must_use]
    pub const fn is_found(&self) -> bool {
        self.found
    }

    /// `currentPath`: the matched node's path relative to the root, once a
    /// step has matched.
    #[must_use]
    pub fn matched_path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// `collectResults`' `rootIncludePath`: the current path, or — inside
    /// a re-aggregation — the path the first one started at.
    #[must_use]
    pub fn root_include_path(&self) -> Option<&str> {
        self.stack
            .first()
            .map(String::as_str)
            .or(self.path.as_deref())
    }

    /// The size of `aggregateStack`.
    #[must_use]
    pub fn aggregate_depth(&self) -> usize {
        self.stack.len()
    }

    /// `elements[depth]`, which Java indexes unguarded: an include whose
    /// `path` holds no element throws `ArrayIndexOutOfBoundsException` the
    /// first time a walk consults it.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] for that exception.
    pub fn element(&self, definition_path: &str) -> IndexResult<&'rules str> {
        let elements = self.include.elements();
        elements
            .get(self.depth)
            .map(String::as_str)
            .ok_or_else(|| IndexError::DefinitionRejected {
                definition_path: definition_path.to_owned(),
                exception: "ArrayIndexOutOfBoundsException".to_owned(),
                details: format!(
                    "Index {} out of bounds for length {} (an aggregate include whose path has \
                     no element)",
                    self.depth,
                    elements.len()
                ),
            })
    }

    /// `isPatternBased`: whether the current element is `*`.
    ///
    /// # Errors
    ///
    /// As [`Self::element`].
    pub fn is_pattern_based(&self, definition_path: &str) -> IndexResult<bool> {
        Ok(self.element(definition_path)? == MATCH_ALL)
    }

    /// `Matcher.match(name, nodeState)`; `None` for `FAIL`.
    ///
    /// # Errors
    ///
    /// As [`Self::element`], and the type reads of a last step.
    pub fn step(
        &self,
        name: &str,
        node: &NodeState<'_>,
        definition_path: &str,
    ) -> IndexResult<Option<Self>> {
        let last = self.depth + 1 == self.include.elements().len();
        // `NodeInclude.match` tests the type before the element.
        if let Included::Node(include) = self.include
            && last
            && let Some(primary_type) = &include.primary_type
            && !matching_type(primary_type, node)?
        {
            return Ok(None);
        }
        let element = self.element(definition_path)?;
        if element != MATCH_ALL && element != name {
            return Ok(None);
        }
        let path = match &self.path {
            None => name.to_owned(),
            Some(path) => format!("{path}/{name}"),
        };
        Ok(Some(Self {
            include: self.include,
            root_include: self.root_include,
            depth: self.depth,
            found: last,
            path: Some(path),
            stack: self.stack.clone(),
        }))
    }

    /// `Matcher.nextSet`: one element deeper for a `CONTINUE`; for a node
    /// include's `MATCH_FOUND`, the includes of the matched node's own
    /// type's aggregate — unless that would make the stack reach the root
    /// aggregate's limit.
    ///
    /// # Errors
    ///
    /// Propagates the type reads.
    pub fn next_set(
        &self,
        rules: &'rules IndexingRules,
        node: &NodeState<'_>,
        destination: &mut Vec<Self>,
    ) -> IndexResult<()> {
        if !self.found {
            destination.push(Self {
                depth: self.depth + 1,
                found: false,
                ..self.clone()
            });
            return Ok(());
        }
        // `PropertyInclude.getAggregate` is null.
        if !matches!(self.include, Included::Node(_)) {
            return Ok(());
        }
        let Some(next) = own_aggregate(rules, node)? else {
            return Ok(());
        };
        let limit = usize::try_from(DEFAULT_REAGGREGATION_LIMIT).unwrap_or(usize::MAX);
        if self.stack.len() + 1 >= limit {
            return Ok(());
        }
        let mut stack = self.stack.clone();
        stack.extend(self.path.clone());
        for include in &next.includes {
            destination.push(Self {
                include: Included::Node(include),
                root_include: self.root_include,
                depth: 0,
                found: false,
                path: self.path.clone(),
                stack: stack.clone(),
            });
        }
        Ok(())
    }
}
