//! `PropertyIndexEditor`, incrementally, at one owner
//! (`write-content-edits.md` §4.1–§4.4, `write-index-lifecycle.md` §6.1):
//! per node, the before and after keys of the indexed properties that
//! changed, the intersection dropped, removals before insertions; on the
//! root editor's `leave`, `:index` created and the touched unique keys
//! checked.
//!
//! Paths are owner-relative (§4.1): the path filter is evaluated on them
//! and they are what the storage holds. The key derivation is plan 0007's
//! (`keys_for_property`), so a rebuild and an edit agree on what a value
//! contributes; the node-type predicate reads the repository's types.

use std::collections::BTreeSet;

use crate::content::node::{NodeState, PropertyState};
use crate::error::Result;
use crate::index::definition::IndexDefinition;
use crate::index::path_filter::PathVerdict;
use crate::index::property::key_encoding::keys_for_property;
use crate::java_hash::JavaHashSet;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::lifecycle::Judgement;
use super::providers::PropertyEditor;
use super::storage::{self, IndexEntry};
use super::{Cycle, Owner, delta_for, providers::index_failure};

/// One side's index keys: `None` when no indexed property changed there.
type NodeKeySet = Option<BTreeSet<String>>;

/// One property definition's incremental maintenance at its owner.
pub(super) struct PropertyMaintenance<'judged, 'provider> {
    judgement: &'judged Judgement<'provider>,
    editor: &'judged PropertyEditor,
    owner: &'judged Owner<'provider>,
    removed: Vec<IndexEntry>,
    added: Vec<IndexEntry>,
    /// The unique keys inserted, which `leave` checks.
    unique_keys: BTreeSet<String>,
}

/// The keys `property` contributes to `definition`.
pub(super) fn property_keys(
    property: &PropertyState,
    definition: &IndexDefinition,
) -> EditResult<BTreeSet<String>> {
    keys_for_property(
        property,
        &definition.property.value_pattern,
        &definition.path,
    )
    .map(|keys| keys.into_iter().collect())
    .map_err(|error| index_failure(&definition.path, &error))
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

fn property_of(state: Option<&NodeState<'_>>, name: &str) -> Result<Option<PropertyState>> {
    match state {
        Some(state) => state.property(name),
        None => Ok(None),
    }
}

impl<'judged, 'provider> PropertyMaintenance<'judged, 'provider> {
    pub(super) fn new(
        judgement: &'judged Judgement<'provider>,
        editor: &'judged PropertyEditor,
        owner: &'judged Owner<'provider>,
    ) -> Self {
        Self {
            judgement,
            editor,
            owner,
            removed: Vec::new(),
            added: Vec::new(),
            unique_keys: BTreeSet::new(),
        }
    }

    /// `PropertyIndexEditor`'s per-node key sets.
    fn node_keys(&self, change: &NodeChange<'_>) -> EditResult<(NodeKeySet, NodeKeySet)> {
        let definition = &self.editor.definition;
        let predicate = &self.editor.predicate;
        let mut before_keys: NodeKeySet = None;
        let mut after_keys: NodeKeySet = None;
        let mut type_changed = predicate.is_empty();
        for name in ["jcr:primaryType", "jcr:mixinTypes"] {
            if property_of(change.before.as_ref(), name)?
                != property_of(change.after.as_ref(), name)?
            {
                type_changed = true;
            }
        }
        for name in &definition.property.property_names {
            if name.starts_with(':') {
                continue;
            }
            let before = property_of(change.before.as_ref(), name)?;
            let after = property_of(change.after.as_ref(), name)?;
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
        if predicate.is_empty() {
            return Ok((before_keys, after_keys));
        }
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
                Some(state) => predicate
                    .test(state)
                    .map_err(|error| index_failure(&definition.path, &error)),
                None => Ok(false),
            }
        };
        if before_keys.is_some() && !passes(&change.before)? {
            before_keys = None;
        }
        if after_keys.is_some() && !passes(&change.after)? {
            after_keys = None;
        }
        Ok((before_keys, after_keys))
    }

    /// One reported node: its removed keys, then its added ones.
    pub(super) fn node_changed(
        &mut self,
        cycle: &mut Cycle<'_, '_>,
        change: &NodeChange<'_>,
        relative: &str,
    ) -> EditResult<()> {
        if self.editor.definition.path_filter.filter(relative) != PathVerdict::Include {
            return Ok(());
        }
        let (before, after) = self.node_keys(change)?;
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
        let unique = self.editor.definition.property.unique;
        let segments: Vec<&str> = self.judgement.segments.iter().map(String::as_str).collect();
        let absolute = self.owner.absolute(relative);
        for key in before {
            storage::remove(&mut cycle.tree, &segments, ":index", &key, relative, unique)?;
            self.removed.push(IndexEntry::new(key, &absolute));
        }
        for key in after {
            storage::insert(&mut cycle.tree, &segments, ":index", &key, relative, unique)?;
            if unique {
                self.unique_keys.insert(key.clone());
            }
            self.added.push(IndexEntry::new(key, &absolute));
        }
        Ok(())
    }

    /// The root editor's `leave`: `:index` exists, and every unique key
    /// inserted has one entry (`checkUniquenessConstraints`).
    pub(super) fn leave(self, cycle: &mut Cycle<'_, '_>) -> EditResult<()> {
        let segments: Vec<&str> = self.judgement.segments.iter().map(String::as_str).collect();
        storage::ensure(&mut cycle.tree, &segments, ":index")?;
        for key in &self.unique_keys {
            let entries = storage::unique_entries(&mut cycle.tree, &segments, ":index", key)?;
            if entries.len() > 1 {
                return Err(uniqueness_violation(
                    &self.judgement.index_path,
                    &self.editor.definition.property.property_names,
                    key,
                    &entries,
                ));
            }
        }
        let delta = delta_for(&mut cycle.report, &self.judgement.index_path);
        delta.removed.extend(self.removed);
        delta.added.extend(self.added);
        Ok(())
    }
}

/// `CommitFailedException(CONSTRAINT, 30)` as `PropertyIndexEditor`
/// words it: the property names as a Java `Set` prints them, and
/// `getFirstDuplicate`'s `key + ": " + query(key)` — the key's stored
/// `entry` values, newest first as `UniqueEntryStoreStrategy.insert`
/// prepends them, joined by `", "`.
pub(super) fn uniqueness_violation(
    index_path: &str,
    property_names: &[String],
    key: &str,
    entries: &[String],
) -> EditError {
    let mut names = JavaHashSet::new();
    for name in property_names {
        names.insert(name.clone());
    }
    let names: Vec<&str> = names.iter().collect();
    EditError::rule(
        "IndexUpdate",
        index_path,
        format!(
            "constraint 30: Uniqueness constraint violated property [{}] having value {key}: \
             {}",
            names.join(", "),
            entries.join(", ")
        ),
    )
}
