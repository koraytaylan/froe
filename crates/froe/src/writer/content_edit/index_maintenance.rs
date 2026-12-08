//! Oak's synchronous `IndexUpdate` cycle, incrementally (specification
//! §3.6 and §4): the property, unique and reference indexes a commit
//! maintains, updated for exactly the nodes the batch changed.
//!
//! The definitions are the root-level ones `IndexUpdate.isIncluded` admits
//! to a synchronous commit. Each is maintained, left to its asynchronous
//! lane (which replays the change itself), or refused by name when Oak's
//! commit would act on it in a way froe does not reproduce — a pending
//! reindex, a missing provider, a pending disable, a synchronous counter, a
//! hybrid Lucene definition, or a property definition without
//! `propertyNames`.
//!
//! Per node, the before and after keys follow `PropertyIndexEditor`'s
//! diff — keys of the indexed properties that changed, the intersection
//! dropped — with the key derivation of plan 0007 (`keys_for_property`), so
//! a rebuild and an edit agree on what a value contributes. The storage is
//! updated in a second overlay over the written content root, removals
//! before insertions as Oak's strategies do, with the approximate counters
//! drawn at Oak's own call sites.

mod references;
mod storage;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use crate::content::node::{NodeState, PropertyState};
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::index::definition::{IndexDefinition, IndexType};
use crate::index::path_filter::PathVerdict;
use crate::index::property::key_encoding::keys_for_property;
use crate::index::property::type_predicate::TypePredicate;
use crate::index::{converting_strings, strict_boolean};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::changes::{NodeChange, for_each_node_change};
use crate::writer::content_edit::index_selection::is_included;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::{ContentChange, EditTree};

pub use storage::IndexEntry;

/// What the batch does to one maintained definition.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DefinitionDelta {
    /// The definition's path.
    pub path: String,
    /// Entries removed, as `(key, path)`.
    pub removed: Vec<IndexEntry>,
    /// Entries added, as `(key, path)`.
    pub added: Vec<IndexEntry>,
}

/// What the index stage did and left to others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexReport {
    /// The synchronous definitions maintained, with their entry deltas.
    pub maintained: Vec<DefinitionDelta>,
    /// The asynchronous definitions that will catch up on their lane, with
    /// the lane's name.
    pub on_lane: Vec<(String, String)>,
    /// Selected definitions Oak skips (`corrupt`, `disabled`, `ordered`).
    pub skipped: Vec<String>,
}

/// A maintained definition.
pub(crate) struct Maintained<'provider> {
    pub(crate) definition: IndexDefinition,
    pub(crate) segments: Vec<String>,
    predicate: TypePredicate,
    node: NodeState<'provider>,
}

fn refuse(rule: &'static str, path: &str, details: impl Into<String>) -> EditError {
    EditError::rule(rule, path, details)
}

/// Sorts a definition by its type: `Ok(true)` when froe maintains it,
/// `Ok(false)` when it is skipped or left to its asynchronous lane (and
/// recorded in `report`), an error when Oak's commit would not proceed.
fn classify_type(
    index_type: &IndexType,
    lanes: Vec<String>,
    path: &str,
    report: &mut IndexReport,
) -> EditResult<bool> {
    match index_type {
        IndexType::Property | IndexType::Reference => Ok(true),
        IndexType::Disabled { .. } | IndexType::Ordered => {
            report.skipped.push(path.to_owned());
            Ok(false)
        }
        IndexType::Counter => Err(refuse(
            "R-sync-counter",
            path,
            "a synchronous counter definition",
        )),
        IndexType::Lucene if lanes.iter().any(|lane| lane == "sync") => Err(refuse(
            "R-hybrid",
            path,
            "a hybrid Lucene definition keeps a synchronous :property-index froe does not maintain",
        )),
        IndexType::Lucene => {
            let lane = lanes
                .into_iter()
                .find(|lane| lane != "nrt" && lane != "sync")
                .unwrap_or_default();
            report.on_lane.push((path.to_owned(), lane));
            Ok(false)
        }
        IndexType::Elasticsearch | IndexType::Unknown(_) => Err(refuse(
            "R-reindex",
            path,
            format!(
                "no synchronous provider for type {}; Oak would flag it for reindex",
                index_type.stored_name()
            ),
        )),
    }
}

/// Classifies every root-level definition.
fn select<'provider>(
    root: &NodeState<'provider>,
    report: &mut IndexReport,
) -> EditResult<Vec<Maintained<'provider>>> {
    let Some(index) = root.child_node("oak:index")? else {
        return Ok(Vec::new());
    };
    let mut maintained = Vec::new();
    for (name, node) in index.child_node_entries()? {
        let path = format!("/oak:index/{name}");
        let lanes = converting_strings(node.property("async")?.as_ref());
        if !is_included(&node)? {
            let lane = lanes.into_iter().next().unwrap_or_default();
            report.on_lane.push((path, lane));
            continue;
        }
        let definition = IndexDefinition::read(&node, &path)
            .map_err(|error| refuse("IndexUpdate", &path, error.to_string()))?;
        if !definition.is_maintained_by_oak() {
            continue;
        }
        let Some(index_type) = definition.index_type.clone() else {
            continue;
        };
        if definition.reindex.flagged {
            return Err(refuse(
                "R-reindex",
                &path,
                "reindex is pending; Oak's next commit reindexes it",
            ));
        }
        if !classify_type(&index_type, lanes, &path, report)? {
            continue;
        }
        if definition.reindex.corrupt_since.is_some() {
            report.skipped.push(path);
            continue;
        }
        if !definition.supersedes.is_empty()
            && strict_boolean(node.property(":disableIndexesOnNextCycle")?.as_ref())
        {
            return Err(refuse(
                "R-disabler",
                &path,
                "superseded indexes are disabled on the next cycle",
            ));
        }
        if index_type == IndexType::Property && definition.property.property_names.is_empty() {
            return Err(refuse(
                "R-no-property-names",
                &path,
                "Oak 1.90.0 cannot commit with a property definition lacking propertyNames",
            ));
        }
        if !definition.mount_children().is_empty() {
            return Err(refuse(
                "R-mount",
                &path,
                "composite-mount index storage is not maintained",
            ));
        }
        let predicate = TypePredicate::new(root, &definition.property.declaring_node_types)
            .map_err(|error| refuse("IndexUpdate", &path, error.to_string()))?;
        maintained.push(Maintained {
            segments: vec!["oak:index".to_owned(), name],
            definition,
            predicate,
            node,
        });
    }
    Ok(maintained)
}

/// The keys `property` contributes to `definition`.
fn property_keys(
    property: &PropertyState,
    definition: &IndexDefinition,
) -> EditResult<BTreeSet<String>> {
    keys_for_property(
        property,
        &definition.property.value_pattern,
        &definition.path,
    )
    .map(|keys| keys.into_iter().collect())
    .map_err(|error| refuse("R-value-pattern", &definition.path, error.to_string()))
}

/// `getMatchingKeys`: the keys of every indexed property of a state.
fn all_keys(node: &NodeState<'_>, definition: &IndexDefinition) -> EditResult<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    for name in &definition.property.property_names {
        if name.starts_with(':') {
            continue;
        }
        if let Some(property) = node.property(name)? {
            keys.extend(property_keys(&property, definition)?);
        }
    }
    Ok(keys)
}

/// One side's index keys: `None` when no indexed property changed there.
type NodeKeySet = Option<BTreeSet<String>>;

/// `PropertyIndexEditor`'s per-node key sets: `None` when the editor never
/// saw an indexed property change, as Oak's null sets.
fn node_keys(
    change: &NodeChange<'_>,
    maintained: &Maintained<'_>,
) -> EditResult<(NodeKeySet, NodeKeySet)> {
    let definition = &maintained.definition;
    let mut before_keys: Option<BTreeSet<String>> = None;
    let mut after_keys: Option<BTreeSet<String>> = None;
    let mut type_changed = maintained.predicate.is_empty();
    let property = |state: &Option<NodeState<'_>>, name: &str| -> Result<Option<PropertyState>> {
        match state {
            Some(state) => state.property(name),
            None => Ok(None),
        }
    };
    for name in ["jcr:primaryType", "jcr:mixinTypes"] {
        if property(&change.before, name)? != property(&change.after, name)? {
            type_changed = true;
        }
    }
    for name in &definition.property.property_names {
        if name.starts_with(':') {
            continue;
        }
        let before = property(&change.before, name)?;
        let after = property(&change.after, name)?;
        if before == after {
            continue;
        }
        if let Some(before) = &before {
            before_keys
                .get_or_insert_with(BTreeSet::new)
                .extend(property_keys(before, definition)?);
        }
        if let Some(after) = &after {
            after_keys
                .get_or_insert_with(BTreeSet::new)
                .extend(property_keys(after, definition)?);
        }
    }
    if !maintained.predicate.is_empty() {
        // `applyTypeRestrictions`.
        if type_changed {
            before_keys = match &change.before {
                Some(before) => Some(all_keys(before, definition)?),
                None => None,
            };
            after_keys = match &change.after {
                Some(after) => Some(all_keys(after, definition)?),
                None => None,
            };
        }
        let passes = |state: &Option<NodeState<'_>>| -> EditResult<bool> {
            match state {
                Some(state) => maintained
                    .predicate
                    .test(state)
                    .map_err(|error| refuse("IndexUpdate", &definition.path, error.to_string())),
                None => Ok(false),
            }
        };
        if before_keys.is_some() && !passes(&change.before)? {
            before_keys = None;
        }
        if after_keys.is_some() && !passes(&change.after)? {
            after_keys = None;
        }
    }
    Ok((before_keys, after_keys))
}

/// Applies one node's change to the property definition at `position`:
/// its removed keys, then its added ones, recording each in `delta` and
/// the unique keys added in `unique_keys`.
fn update_property_index(
    tree: &mut EditTree<'_>,
    change: &NodeChange<'_>,
    maintained: &Maintained<'_>,
    delta: &mut DefinitionDelta,
    unique_keys: &mut BTreeMap<usize, BTreeSet<String>>,
    position: usize,
) -> EditResult<()> {
    let (before, after) = node_keys(change, maintained)?;
    if before.is_none() && after.is_none() {
        return Ok(());
    }
    let mut before = before.unwrap_or_default();
    let mut after = after.unwrap_or_default();
    let common: Vec<String> = before.intersection(&after).cloned().collect();
    for key in &common {
        before.remove(key);
        after.remove(key);
    }
    if before.is_empty() && after.is_empty() {
        return Ok(());
    }
    let unique = maintained.definition.property.unique;
    let segments: Vec<&str> = maintained.segments.iter().map(String::as_str).collect();
    for key in before {
        storage::remove(
            tree,
            &segments,
            ":index",
            &key,
            change.path.as_str(),
            unique,
        )?;
        delta
            .removed
            .push(IndexEntry::new(key, change.path.as_str()));
    }
    for key in after {
        storage::insert(
            tree,
            &segments,
            ":index",
            &key,
            change.path.as_str(),
            unique,
        )?;
        if unique {
            unique_keys.entry(position).or_default().insert(key.clone());
        }
        delta.added.push(IndexEntry::new(key, change.path.as_str()));
    }
    Ok(())
}

/// Runs the synchronous index cycle for `changes`, entering its storage
/// writes into an overlay over the written content root `after_root`.
pub(crate) fn maintain<'provider>(
    provider: &'provider dyn SegmentProvider,
    head: RecordIdentifier,
    after_root: RecordIdentifier,
    changes: &[ContentChange],
) -> EditResult<(EditTree<'provider>, IndexReport)> {
    let root = NodeState::new(provider, after_root);
    let mut report = IndexReport::default();
    let maintained = select(&root, &mut report)?;
    report.on_lane.sort();
    report.skipped.sort();
    let mut tree = EditTree::over_root(provider, head, after_root)?;
    let mut deltas: Vec<DefinitionDelta> = maintained
        .iter()
        .map(|maintained| DefinitionDelta {
            path: maintained.definition.path.clone(),
            ..DefinitionDelta::default()
        })
        .collect();
    let mut unique_keys: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let mut references = references::ReferenceChanges::default();
    let has_references = maintained
        .iter()
        .any(|maintained| maintained.definition.index_type == Some(IndexType::Reference));

    for_each_node_change(
        provider,
        changes,
        |change: NodeChange<'_>| -> EditResult<()> {
            if change.is_hidden() {
                return Ok(());
            }
            if has_references {
                references.collect(&change)?;
            }
            for (position, maintained) in maintained.iter().enumerate() {
                if maintained.definition.index_type != Some(IndexType::Property) {
                    continue;
                }
                if maintained
                    .definition
                    .path_filter
                    .filter(change.path.as_str())
                    != PathVerdict::Include
                {
                    continue;
                }
                update_property_index(
                    &mut tree,
                    &change,
                    maintained,
                    &mut deltas[position],
                    &mut unique_keys,
                    position,
                )?;
            }
            Ok(())
        },
    )?;

    for (position, maintained) in maintained.iter().enumerate() {
        let segments: Vec<&str> = maintained.segments.iter().map(String::as_str).collect();
        match maintained.definition.index_type {
            Some(IndexType::Property) => {
                // `checkUniquenessConstraints` begins with `child(":index")`.
                storage::ensure(&mut tree, &segments, ":index")?;
                for key in unique_keys.get(&position).into_iter().flatten() {
                    let count = storage::unique_count(&mut tree, &segments, key)?;
                    if count > 1 {
                        return Err(refuse(
                            "IndexUpdate",
                            &maintained.definition.path,
                            format!(
                                "constraint 30: uniqueness constraint violated for key {key} \
                                 ({count} entries)"
                            ),
                        ));
                    }
                }
            }
            Some(IndexType::Reference) => {
                references.apply(&mut tree, &segments, maintained, &mut deltas[position])?;
            }
            _ => {}
        }
    }
    report.maintained = deltas;
    Ok((tree, report))
}
