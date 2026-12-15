//! Oak's query indexes: definitions, asynchronous lanes, status nodes and
//! the structures each index type stores in the repository.
//!
//! An Oak index is three things, and this module models all three:
//!
//! * a **definition** — a child of a node named `oak:index` whose
//!   `jcr:primaryType` is `oak:QueryIndexDefinition` and which carries a
//!   `type` ([`definition`]);
//! * an **asynchronous lane** — an entry under `/:async` recording the
//!   checkpoint a lane has indexed up to ([`lanes`]);
//! * **storage** — the hidden children an index writes: `:index` for the
//!   property family ([`property`]), `:references` and `:weakreferences`
//!   for the reference index, `:cnt` counters for the counter index
//!   ([`counter`]), and `:data` for Lucene ([`lucene`]).
//!
//! Everything here is read-only. The specifications it implements are
//! `docs/analysis/index-definitions.md`,
//! `docs/analysis/index-property-storage.md` and
//! `docs/analysis/index-lucene-storage.md`; where a rule below looks
//! arbitrary, those documents cite the Java method it came from.
//!
//! # Reading type strictly is the whole game
//!
//! Oak's typed getters on a node are **strict**: `getName` returns a value
//! only for a single `NAME`, `getNames` only for a `NAMES` array,
//! `getBoolean` only for a `BOOLEAN`, and so on. A read through
//! `PropertyState.getValue(Type)` **converts**. Which kind of read each of
//! Oak's own consumers performs is observable, because the consumers
//! disagree: a `propertyNames` stored as a `STRING` is *indexed* by the
//! editor, which converts, and never *selected* by the query planner, which
//! does not. This module reproduces each read at the strictness its Oak
//! consumer uses and reports the disagreement as an [`IndexWarning`] rather
//! than silently picking one side.
//!
//! # Every reader takes a provider and a root
//!
//! Readers take `&dyn SegmentProvider` plus a root record identifier, the
//! way [`crate::content::NodeState`] does, rather than a
//! [`crate::store::Repository`]. The mutating plans run the same readers
//! over an open write session before publication, where no `Repository`
//! exists yet.

use std::collections::HashMap;
use std::fmt;

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};

pub mod counter;
pub mod definition;
pub mod definitions_json;
pub mod definitions_json_reader;
pub mod discovery;
pub mod inventory;
pub mod lanes;
pub mod lucene;
pub mod path_filter;
pub mod property;
pub mod status;
pub mod value_pattern;

pub use definition::{IndexDefinition, IndexType, IndexingMode, ReindexState, index_paths};
pub use definitions_json::{ChildFilter, RenderOptions, render as render_definitions_json};
pub use inventory::{IndexInfo, IndexInventory};
pub use lanes::{AsyncLane, AsyncLanes};
pub use path_filter::{PathFilter, PathVerdict};
pub use status::{StatusNode, StoredDefinition, definition_drift};
pub use value_pattern::ValuePattern;

/// The name of the node definitions live under, at the root and, in stores
/// that allow it, anywhere in the content tree.
pub const INDEX_DEFINITIONS_NAME: &str = "oak:index";

/// The `jcr:primaryType` a node must carry, as a single `NAME`, for Oak's
/// indexer to treat it as a definition.
pub const INDEX_DEFINITIONS_NODE_TYPE: &str = "oak:QueryIndexDefinition";

/// The hidden child the property family stores its entries under.
pub const INDEX_CONTENT_NODE_NAME: &str = ":index";

/// The node the asynchronous indexer keeps its per-lane state on.
pub const ASYNC_NODE_NAME: &str = ":async";

/// The result of an index read.
pub type IndexResult<Value> = std::result::Result<Value, IndexError>;

/// A failure that belongs to one definition, or to the store as a whole.
///
/// Anything attributable to a single definition that Oak itself tolerates is
/// an [`IndexWarning`] rather than a variant here; a variant is for the cases
/// where Oak throws, so that froe refuses where Oak refuses instead of
/// inventing a reading.
#[derive(Debug)]
#[non_exhaustive]
pub enum IndexError {
    /// Reading a record failed. This belongs to no single definition.
    Record(crate::Error),
    /// An `async` property named no lane: every value was `sync` or `nrt`,
    /// or there were none. Oak's `IndexUtils.getAsyncLaneName` throws here.
    NoLaneName {
        /// The definition whose `async` property named no lane.
        definition_path: String,
    },
    /// An `async` property named more than one lane, which
    /// `IndexUtils.getAsyncLaneName` also throws on.
    SeveralLaneNames {
        /// The definition whose `async` property named several lanes.
        definition_path: String,
        /// The candidate names, sorted, with `sync` and `nrt` removed.
        lane_names: Vec<String>,
    },
    /// An `includedPaths` or `excludedPaths` value was not an absolute path.
    /// Oak's `PathFilter` constructor throws before it does anything else.
    RelativeFilterPath {
        /// The definition carrying the offending value.
        definition_path: String,
        /// Whether the value came from the include set or the exclude set.
        path_set: FilterPathSet,
        /// The offending value.
        value: String,
    },
    /// Unifying the include set against the exclude set left it empty, which
    /// Oak's `PathFilter` constructor refuses.
    EmptyIncludeSet {
        /// The definition whose filter cannot be constructed.
        definition_path: String,
        /// The include set as read, before unifying (`/` when absent),
        /// which Oak's message prints.
        includes: Vec<String>,
        /// The exclude set as read, before unifying.
        excludes: Vec<String>,
    },
    /// A single-valued `valueIncludedPrefixes` or `valueExcludedPrefixes` was
    /// not a `STRING`. Oak reads it as `null` and then throws a
    /// `NullPointerException` inside `ValuePattern.matches`, so the
    /// definition is one Oak cannot index at all.
    NonStringPrefixValue {
        /// The definition carrying the offending property.
        definition_path: String,
        /// The property name, `valueIncludedPrefixes` or
        /// `valueExcludedPrefixes`.
        property_name: String,
    },
    /// A value reached the definition's `valuePattern` and Java would not
    /// answer: the pattern does not compile (`PatternSyntaxException`),
    /// Java throws matching it, or the match is past froe's bounds. Oak's
    /// commit fails on each.
    ValuePatternFailed {
        /// The definition carrying the pattern.
        definition_path: String,
        /// The stored pattern text, for the operator to read.
        pattern: String,
        /// What the regular-expression engine reported.
        reason: String,
    },
    /// A Lucene definition declares something this plan does not
    /// reproduce. Each such construct writes a field froe would not, and
    /// a silently missing field is a query that stops matching, so the
    /// reindex refuses the definition rather than building part of it.
    UnsupportedDefinition {
        /// The definition that cannot be rebuilt.
        definition_path: String,
        /// What it declares, named for the operator.
        feature: String,
    },
    /// A definition Oak's own `IndexDefinition` throws on while it is built
    /// (`PropertyDefinition.validate`, `IndexingRule.validateRuleDefinition`,
    /// the function parser), so no Oak editor exists for it either.
    DefinitionRejected {
        /// The definition.
        definition_path: String,
        /// The Java exception's simple name.
        exception: String,
        /// Its message, or what raised it.
        details: String,
    },
    /// An `isRegexp` property name Java would not answer: its name
    /// expression does not compile (`PatternSyntaxException`, raised
    /// unguarded by `NamePattern`'s constructor), Java throws matching it,
    /// or the match is past froe's bounds. Oak's indexing fails on each.
    NamePatternFailed {
        /// The definition carrying the pattern.
        definition_path: String,
        /// The pattern text, as stored.
        pattern: String,
        /// What the regular-expression engine reported.
        reason: String,
    },
    /// What Oak's document maker throws making one node's document where
    /// nothing catches it, so the indexing commit fails: a function whose
    /// evaluation empties its stack, an external binary read as a string,
    /// a multi-valued `similarityTags` property read as one value.
    DocumentFailed {
        /// The node's path.
        path: String,
        /// The Java exception's simple name.
        exception: String,
        /// What raised it.
        details: String,
    },
    /// What froe refuses to index as Oak would: a binary's text whose
    /// extraction depends on something froe cannot know, or an analysis
    /// froe does not reproduce.
    Refused {
        /// The property's or the node's path.
        path: String,
        /// The refusal's rule.
        rule: &'static str,
        /// Why.
        reason: String,
    },
    /// An analyzer threw while Lucene inverted a document, where Oak's
    /// commit fails with the exception (`lucene-language-analysis.md`
    /// §3.1).
    AnalysisFailed {
        /// The document's path.
        path: String,
        /// The field being inverted.
        field: String,
        /// The Java exception's class name.
        exception: String,
        /// `Throwable.toString()` of the exception, cause chain included.
        details: String,
    },
    /// A `DATE` value that Jackrabbit's own `ISO8601` refuses.
    /// `FieldFactory.dateToLong` throws an unchecked exception there and
    /// Oak's fulltext editor does not catch it, so the indexing commit
    /// fails rather than the document being skipped.
    UnparseableDate {
        /// The value, as it is stored.
        value: String,
    },
    /// `/oak:index/nodetype` is absent, or its `type` does not read strictly
    /// as the `STRING` `property`. Oak's index path service refuses the whole
    /// enumeration here, before it chooses a branch.
    NodeTypeIndexUnusable {
        /// What was found instead, for the message.
        found: String,
    },
    /// The node-type index declares `oak:QueryIndexDefinition`, so the
    /// enumeration takes the query branch — but no `property` index with an
    /// `:index` child covers `jcr:primaryType` or `jcr:mixinTypes`, which is
    /// the state Oak's own `NodeTypeIndex.query` throws on.
    NodeTypeIndexHasNoData {
        /// The property whose lookup found nothing.
        property_name: String,
    },
}

impl From<crate::Error> for IndexError {
    fn from(error: crate::Error) -> Self {
        IndexError::Record(error)
    }
}

impl fmt::Display for IndexError {
    #[allow(clippy::too_many_lines, reason = "one arm per variant")]
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexError::Record(source) => write!(formatter, "{source}"),
            IndexError::NoLaneName { definition_path } => write!(
                formatter,
                "the index definition at {definition_path} has an \"async\" property that names \
                 no lane: every value is \"sync\" or \"nrt\""
            ),
            IndexError::SeveralLaneNames {
                definition_path,
                lane_names,
            } => write!(
                formatter,
                "the index definition at {definition_path} names several asynchronous lanes \
                 ({}); Oak accepts exactly one",
                lane_names.join(", ")
            ),
            IndexError::RelativeFilterPath {
                definition_path,
                path_set,
                value,
            } => write!(
                formatter,
                "the index definition at {definition_path} has a relative path {value:?} in its \
                 {path_set} list; Oak requires absolute paths"
            ),
            IndexError::EmptyIncludeSet {
                definition_path, ..
            } => write!(
                formatter,
                "the index definition at {definition_path} excludes every one of its included \
                 paths, so Oak cannot construct its path filter"
            ),
            IndexError::NonStringPrefixValue {
                definition_path,
                property_name,
            } => write!(
                formatter,
                "the index definition at {definition_path} stores a single-valued \
                 {property_name} that is not a STRING; Oak reads it as null and fails on the \
                 first value it tests"
            ),
            IndexError::ValuePatternFailed {
                definition_path,
                pattern,
                reason,
            } => write!(
                formatter,
                "the index definition at {definition_path} restricts values with the regular \
                 expression {pattern:?}, which fails as Java's would: {reason}"
            ),
            IndexError::UnsupportedDefinition {
                definition_path,
                feature,
            } => write!(
                formatter,
                "the index definition at {definition_path} cannot be rebuilt natively: {feature}"
            ),
            IndexError::DefinitionRejected {
                definition_path,
                exception,
                details,
            } => write!(
                formatter,
                "the index definition at {definition_path} is one Oak itself cannot build: \
                 {exception}: {details}"
            ),
            IndexError::NamePatternFailed {
                definition_path,
                pattern,
                reason,
            } => write!(
                formatter,
                "the index definition at {definition_path} names properties with the regular \
                 expression {pattern:?}, which fails as Java's would: {reason}"
            ),
            IndexError::DocumentFailed {
                path,
                exception,
                details,
            } => write!(
                formatter,
                "Oak's document maker throws {exception} making the document of {path}, which \
                 fails its indexing commit: {details}"
            ),
            IndexError::Refused { path, rule, reason } => write!(
                formatter,
                "{rule}: froe does not index {path} as Oak does: {reason}"
            ),
            IndexError::AnalysisFailed {
                path,
                field,
                exception,
                details,
            } => write!(
                formatter,
                "the analyzer throws {exception} inverting {field} of {path}, which fails Oak's \
                 indexing commit: {details}"
            ),
            IndexError::UnparseableDate { value } => write!(
                formatter,
                "the date {value:?} is not one Jackrabbit's own ISO8601 parses, so Oak's \
                 indexing commit fails on it rather than skipping the document"
            ),
            IndexError::NodeTypeIndexUnusable { found } => write!(
                formatter,
                "the node-type index at /oak:index/nodetype is unusable ({found}), so the index \
                 paths cannot be enumerated"
            ),
            IndexError::NodeTypeIndexHasNoData { property_name } => write!(
                formatter,
                "no property index with an :index child covers {property_name}, so the node-type \
                 index cannot be queried for index definitions"
            ),
        }
    }
}

impl std::error::Error for IndexError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            IndexError::Record(source) => Some(source),
            _ => None,
        }
    }
}

/// Which of a path filter's two lists a value came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FilterPathSet {
    /// `includedPaths`.
    Included,
    /// `excludedPaths`.
    Excluded,
}

impl fmt::Display for FilterPathSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FilterPathSet::Included => formatter.write_str("included"),
            FilterPathSet::Excluded => formatter.write_str("excluded"),
        }
    }
}

/// A fact about one definition that is not an error: Oak tolerates it, and a
/// listing must still succeed, but an operator wants to know.
#[derive(Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum IndexWarning {
    /// The definition's `type` or `jcr:primaryType` does not read strictly,
    /// so Oak's indexer skips the node entirely and the index is not
    /// maintained.
    IgnoredByOak {
        /// Which read failed, in Oak's own words.
        condition: String,
    },
    /// A property the editor reads converting and the query planner reads
    /// strictly is stored with a type only the editor accepts. The index is
    /// populated and never selected.
    IndexedButNeverSelected {
        /// The property name.
        property_name: String,
        /// The stored type, as its JCR name plus `[]` when multi-valued.
        stored_type: String,
    },
    /// `valueExcludedPrefixes` is stored with a type the query side reads as
    /// an empty exclusion. The planner then answers queries from an index the
    /// editor never populated with those values: wrong results, not merely an
    /// unused index.
    ExcludedPrefixesIgnoredByQueries {
        /// The stored type, as its JCR name plus `[]` when multi-valued.
        stored_type: String,
    },
    /// `declaringNodeTypes` is not stored as `NAMES`, so Oak's type predicate
    /// matches nothing and the index indexes nothing.
    DeclaringNodeTypesMatchNothing {
        /// The stored type, as its JCR name plus `[]` when multi-valued.
        stored_type: String,
    },
    /// `unique` is stored as something other than a `BOOLEAN`, so every Oak
    /// reader treats the index as a mirror index whatever the value says.
    UniqueIsNotBoolean {
        /// The stored type, as its JCR name plus `[]` when multi-valued.
        stored_type: String,
    },
    /// The definition's parent is not `/oak:index`, so it is a non-root
    /// index. It is listed; the mutating commands refuse it.
    NonRootDefinition,
    /// The store carries mount-decorated hidden children, which froe detects
    /// and reports but does not model.
    CompositeMountPresent {
        /// The decorated child name, such as `:oak-libs-index-data`.
        child_name: String,
    },
    /// The non-root definitions could not be enumerated, with the condition
    /// that held. Oak's own verdict in this state is the same.
    NonRootDefinitionsNotEnumerated {
        /// Which of the path service's conditions held.
        condition: String,
    },
    /// The index path service could not enumerate the non-root definitions,
    /// so they were found by walking the visible tree, as Oak's indexer
    /// finds the definitions it maintains
    /// ([`discovery::discover_definition_paths`]).
    NonRootDefinitionsFoundByWalking {
        /// Which of the path service's conditions held.
        condition: String,
    },
}

impl fmt::Display for IndexWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexWarning::IgnoredByOak { condition } => write!(
                formatter,
                "ignored by Oak's indexer ({condition}), so this index is not maintained"
            ),
            IndexWarning::IndexedButNeverSelected {
                property_name,
                stored_type,
            } => write!(
                formatter,
                "{property_name} is stored as {stored_type}; the editor converts it and indexes \
                 it, but the query planner reads it strictly and never selects this index"
            ),
            IndexWarning::ExcludedPrefixesIgnoredByQueries { stored_type } => write!(
                formatter,
                "valueExcludedPrefixes is stored as {stored_type}; queries ignore the exclusion \
                 and answer from an index the editor never populated with those values"
            ),
            IndexWarning::DeclaringNodeTypesMatchNothing { stored_type } => write!(
                formatter,
                "declaringNodeTypes is stored as {stored_type} rather than Name[], so Oak's type \
                 predicate matches nothing and this index indexes nothing"
            ),
            IndexWarning::UniqueIsNotBoolean { stored_type } => write!(
                formatter,
                "unique is stored as {stored_type} rather than Boolean, so Oak treats this as a \
                 mirror index whatever the value says"
            ),
            IndexWarning::NonRootDefinition => {
                formatter.write_str("the definition is not a child of /oak:index")
            }
            IndexWarning::CompositeMountPresent { child_name } => write!(
                formatter,
                "the hidden child {child_name} belongs to a composite-store mount, which froe \
                 reports but does not model"
            ),
            IndexWarning::NonRootDefinitionsNotEnumerated { condition } => write!(
                formatter,
                "non-root index definitions were not enumerated ({condition})"
            ),
            IndexWarning::NonRootDefinitionsFoundByWalking { condition } => write!(
                formatter,
                "Oak's index path service lists no non-root definition here ({condition}), so \
                 they were found by walking the tree, as Oak's indexer finds the definitions it \
                 maintains"
            ),
        }
    }
}

/// The stored type of `property`, as its JCR name plus `[]` when the property
/// is multi-valued. This is what an [`IndexWarning`] names, so an operator can
/// see the type Oak actually saw.
pub(crate) fn stored_type_name(property: &PropertyState) -> String {
    let base = property.property_type.jcr_name();
    match property.values {
        PropertyValues::Single(_) => base.to_owned(),
        PropertyValues::Multiple(_) => format!("{base}[]"),
    }
}

/// The children of `node` as Oak's `Tree` API yields them: in the order
/// `:childOrder` names when the property is there, in stored order when it
/// is not.
///
/// `AbstractTree.getChildNames` reads `:childOrder` strictly as `NAMES`,
/// keeps only the names that are children, and drops a child the property
/// does not name — so an ordered node's unlisted child is invisible to
/// every read that goes through a `Tree`, which is how Oak reads an index
/// definition. Stored order in a segment store is the map record's *hash*
/// order, so a read that skips this does not merely lose the operator's
/// ordering: it takes an arbitrary one.
///
/// `docs/analysis/lucene-oak-documents.md` §2.1 and §2.4, which make rule
/// order and property-definition order this order.
pub(crate) fn children_in_tree_order<'provider>(
    node: &NodeState<'provider>,
) -> crate::Result<Vec<(String, NodeState<'provider>)>> {
    let entries = node.child_node_entries()?;
    let Some(order) = node.property(":childOrder")? else {
        return Ok(entries);
    };
    let Some(named) = strict_names(Some(&order)) else {
        return Ok(entries);
    };
    Ok(order_entries_in_tree_order(&entries, named))
}

/// Resolves `named` against `entries` in `O(M + N)`, keeping only listed
/// entries (matching `entries.iter().find(...)` on first occurrence).
fn order_entries_in_tree_order<'provider>(
    entries: &[(String, NodeState<'provider>)],
    named: Vec<String>,
) -> Vec<(String, NodeState<'provider>)> {
    let mut by_name: HashMap<&str, NodeState<'provider>> = HashMap::with_capacity(entries.len());
    for (entry, child) in entries {
        by_name.entry(entry.as_str()).or_insert(*child);
    }
    named
        .into_iter()
        .filter_map(|name| by_name.get(name.as_str()).map(|&child| (name, child)))
        .collect()
}

/// The values of `property` as the slice every read below iterates.
pub(crate) fn values_of(property: &PropertyState) -> &[PropertyValue] {
    match &property.values {
        PropertyValues::Single(value) => std::slice::from_ref(value),
        PropertyValues::Multiple(values) => values.as_slice(),
    }
}

/// Oak's `NodeState.getName`: a value only for a *single* `NAME`.
pub(crate) fn strict_name(property: Option<&PropertyState>) -> Option<&str> {
    let property = property?;
    match (&property.values, property.property_type) {
        (PropertyValues::Single(PropertyValue::Name(text)), PropertyType::Name) => Some(text),
        _ => None,
    }
}

/// Oak's `NodeState.getNames`: values only for a multi-valued `NAMES`.
pub(crate) fn strict_names(property: Option<&PropertyState>) -> Option<Vec<String>> {
    let property = property?;
    match (&property.values, property.property_type) {
        (PropertyValues::Multiple(values), PropertyType::Name) => Some(
            values
                .iter()
                .filter_map(PropertyValue::as_text)
                .collect::<Vec<_>>(),
        ),
        _ => None,
    }
}

/// Oak's `NodeState.getString`: a value only for a *single* `STRING`.
pub(crate) fn strict_string(property: Option<&PropertyState>) -> Option<&str> {
    let property = property?;
    match (&property.values, property.property_type) {
        (PropertyValues::Single(PropertyValue::String(text)), PropertyType::String) => Some(text),
        _ => None,
    }
}

/// Oak's `NodeState.getStrings`: values only for a multi-valued `STRINGS`.
pub(crate) fn strict_strings(property: Option<&PropertyState>) -> Option<Vec<String>> {
    let property = property?;
    match (&property.values, property.property_type) {
        (PropertyValues::Multiple(values), PropertyType::String) => Some(
            values
                .iter()
                .filter_map(PropertyValue::as_text)
                .collect::<Vec<_>>(),
        ),
        _ => None,
    }
}

/// Oak's `NodeState.getBoolean`: `true` only for a *single* `BOOLEAN` whose
/// value is true, `false` for everything else including absence.
pub(crate) fn strict_boolean(property: Option<&PropertyState>) -> bool {
    matches!(
        property.map(|property| (&property.values, property.property_type)),
        Some((
            PropertyValues::Single(PropertyValue::Boolean(true)),
            PropertyType::Boolean
        ))
    )
}

/// Oak's `PropertyState.getValue(Type.STRINGS)`: every value as the string it
/// is stored as, whatever the property's type.
///
/// In a segment store this is not a conversion at all —
/// `SegmentPropertyState.getValue` returns the stored string verbatim for
/// every request that is not `BINARY` — which is why
/// [`PropertyValue::as_text`] is the whole implementation. A binary
/// contributes nothing, as it does to Oak's own key derivation.
pub(crate) fn converting_strings(property: Option<&PropertyState>) -> Vec<String> {
    property.map_or_else(Vec::new, |property| {
        values_of(property)
            .iter()
            .filter_map(PropertyValue::as_text)
            .collect()
    })
}

/// Oak's `PropertyState.getValue(Type.BOOLEAN)` over the first value:
/// `Boolean.parseBoolean` of the stored string, so a `STRING` `"true"`
/// converts to `true` and everything else to `false`.
pub(crate) fn converting_boolean(property: Option<&PropertyState>) -> bool {
    property
        .and_then(|property| values_of(property).first())
        .and_then(PropertyValue::as_text)
        .is_some_and(|text| text.eq_ignore_ascii_case("true"))
}

/// Oak's `PropertyState.getValue(Type.LONG)` over the first value:
/// `Long.parseLong` of the stored string, so a `STRING` `"500"` converts.
/// `None` where Java would throw a `NumberFormatException`.
pub(crate) fn converting_long(property: Option<&PropertyState>) -> Option<i64> {
    let text = property
        .and_then(|property| values_of(property).first())
        .and_then(PropertyValue::as_text)?;
    crate::java::parse_java_signed_decimal(&text, i64::MIN.into(), i64::MAX.into())
        .and_then(|value| i64::try_from(value).ok())
}

#[cfg(test)]
mod tests {
    use super::{children_in_tree_order, order_entries_in_tree_order, strict_string};
    use crate::content::node::NodeState;
    use crate::writer::content_edit::fixture::{self, Node};

    fn with_node(root: &Node, check: impl FnOnce(&NodeState<'_>)) {
        let mut writer = fixture::writer();
        let record = fixture::write(&mut writer, root);
        let store = writer.finish().expect("segments");
        check(&NodeState::new(&store, record));
    }

    fn naive_order_entries<'provider>(
        entries: &[(String, NodeState<'provider>)],
        named: Vec<String>,
    ) -> Vec<(String, NodeState<'provider>)> {
        named
            .into_iter()
            .filter_map(|name| {
                entries
                    .iter()
                    .find(|(entry, _)| *entry == name)
                    .map(|(_, child)| (name, *child))
            })
            .collect()
    }

    fn entry_names<T>(entries: Vec<(String, T)>) -> Vec<String> {
        entries.into_iter().map(|(name, _)| name).collect()
    }

    #[test]
    fn children_in_tree_order_handles_empty_missing_duplicate_reversed_and_partial() {
        let base = Node::default()
            .child("a", Node::default())
            .child("b", Node::default())
            .child("c", Node::default());

        // Without `:childOrder`, stored order is returned.
        with_node(&base, |node| {
            let entries = entry_names(node.child_node_entries().expect("entries"));
            let ordered = entry_names(children_in_tree_order(node).expect("ordered"));
            assert_eq!(ordered, entries);
        });

        // Non-NAMES `:childOrder` falls back to stored order.
        with_node(&base.clone().string(":childOrder", "c"), |node| {
            let entries = entry_names(node.child_node_entries().expect("entries"));
            let ordered = entry_names(children_in_tree_order(node).expect("ordered"));
            assert_eq!(ordered, entries);
        });

        let cases: &[(&[&str], &[&str])] = &[
            (&[], &[]),
            (&["x", "y"], &[]),
            (&["c", "b", "a"], &["c", "b", "a"]),
            (&["b"], &["b"]),
            (&["c", "x", "a", "c"], &["c", "a", "c"]),
        ];
        for (listed, expected) in cases {
            let node = base.clone().names(":childOrder", listed);
            with_node(&node, |state| {
                let actual = entry_names(children_in_tree_order(state).expect("ordered"));
                assert_eq!(actual, *expected, "listed={listed:?}");
            });
        }
    }

    fn resolved_ids(entries: Vec<(String, NodeState<'_>)>) -> Vec<(String, String)> {
        entries
            .into_iter()
            .map(|(name, state)| {
                let id = strict_string(state.property("id").expect("prop").as_ref())
                    .expect("id")
                    .to_owned();
                (name, id)
            })
            .collect()
    }

    #[test]
    fn order_entries_in_tree_order_matches_naive_on_duplicate_entries() {
        let fixture_tree = Node::default()
            .child("a", Node::default().string("id", "first"))
            .child("b", Node::default().string("id", "second"))
            .child("c", Node::default().string("id", "third"));
        with_node(&fixture_tree, |state| {
            let base = state.child_node_entries().expect("entries");
            let a_first = base.iter().find(|(n, _)| n == "a").expect("a").1;
            let b_node = base.iter().find(|(n, _)| n == "b").expect("b").1;
            let c_node = base.iter().find(|(n, _)| n == "c").expect("c").1;
            let entries = vec![
                ("a".to_owned(), a_first),
                ("b".to_owned(), b_node),
                ("a".to_owned(), c_node),
            ];
            let cases: &[&[&str]] = &[
                &[],
                &["x"],
                &["a"],
                &["a", "a"],
                &["b", "x", "a", "b"],
                &["a", "b"],
            ];
            for listed in cases {
                let named: Vec<String> = listed.iter().map(|s| (*s).to_owned()).collect();
                let expected = naive_order_entries(&entries, named.clone());
                let actual = order_entries_in_tree_order(&entries, named);
                assert_eq!(
                    resolved_ids(actual),
                    resolved_ids(expected),
                    "listed={listed:?}"
                );
            }
        });
    }

    #[test]
    fn children_in_tree_order_handles_50k_reversed() {
        check_reversed_child_order(|_| {});
    }

    #[test]
    #[ignore = "wall-clock benchmark, run alone with --ignored --test-threads=1"]
    fn reversed_child_order_timing() {
        check_reversed_child_order(|elapsed| {
            assert!(
                elapsed < std::time::Duration::from_secs(1),
                "children_in_tree_order took {elapsed:?} for 50,000 children"
            );
        });
    }

    fn check_reversed_child_order(check_time: impl FnOnce(std::time::Duration)) {
        const COUNT: usize = 50_000;
        let names: Vec<String> = (0..COUNT).map(|i| format!("c{i}")).collect();
        let reversed: Vec<String> = names.iter().rev().cloned().collect();
        let reversed_refs: Vec<&str> = reversed.iter().map(String::as_str).collect();
        let mut root = Node::default().names(":childOrder", &reversed_refs);
        for name in &names {
            root = root.child(name, Node::default());
        }
        with_node(&root, |state| {
            let start = std::time::Instant::now();
            let ordered = children_in_tree_order(state).expect("ordered");
            let elapsed = start.elapsed();
            let ordered_names = entry_names(ordered);
            assert_eq!(ordered_names, reversed);
            check_time(elapsed);
        });
    }
}
