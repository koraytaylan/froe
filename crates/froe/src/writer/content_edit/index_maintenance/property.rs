//! `PropertyIndexEditor`, incrementally, at one owner
//! (`write-content-edits.md` §4.1–§4.4, `write-index-lifecycle.md` §6.1):
//! per node, the before and after keys of the indexed properties that
//! changed, the intersection dropped, removals before insertions; on the
//! root editor's `leave`, `:index` created and the touched unique keys
//! checked.
//!
//! Paths are owner-relative (§4.1): the path filter is evaluated on them
//! and they are what the storage holds. The key derivation is plan 0007's
//! (`encode_key` over the pattern-matched values), so a rebuild and an
//! edit agree on what a value contributes; the node-type predicate reads
//! the repository's types.
//!
//! A unique definition's check (§4.3) is replayed in Oak's order: the key
//! sets are the `HashSet`s Oak builds (`ValuePatternUtil.read`, then
//! `PropertyIndexUtil.encode`, unioned in the diff's property order), the
//! nodes are taken in the order their editors `leave` (`MapRecord.compare`
//! order, children before parents), and `keysToCheckForUniqueness` is a
//! `HashSet` whose first duplicate, in Java's iteration order, is the one
//! reported.

use std::collections::HashMap;

use crate::content::node::{NodeState, PropertyState};
use crate::content::property::PropertyType;
use crate::error::Result;
use crate::index::definition::IndexDefinition;
use crate::index::path_filter::PathVerdict;
use crate::index::property::key_encoding::encode_key;
use crate::index::values_of;
use crate::java_hash::JavaHashSet;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::indexed_nodes::EventKey;
use super::lifecycle::Judgement;
use super::providers::PropertyEditor;
use super::storage::{self, IndexEntry};
use super::{Cycle, Owner, delta_for, providers::index_failure};

/// One side's index keys, the `HashSet` Oak holds: `None` when no indexed
/// property changed there.
type NodeKeySet = Option<JavaHashSet<String>>;

/// A unique key node's `entry` values, `None` when the node is absent.
type UniqueEntries = Option<Vec<String>>;

/// One node's update of a unique definition, kept for the replay of
/// `keysToCheckForUniqueness` in Oak's order.
pub(super) struct UniqueUpdate {
    order: EventKey,
    /// The owner-relative path the `entry` values hold.
    path: String,
    removed: Vec<String>,
    /// The after keys, in the iteration order of Oak's `afterKeys`.
    added: Vec<String>,
}

impl UniqueUpdate {
    /// The update at the owner-relative `path`.
    pub(super) fn new(path: &str, removed: Vec<String>, added: Vec<String>) -> Self {
        Self {
            order: EventKey::leave(path),
            path: path.to_owned(),
            removed,
            added,
        }
    }
}

/// One property definition's incremental maintenance at its owner.
pub(super) struct PropertyMaintenance<'judged, 'provider> {
    judgement: &'judged Judgement<'provider>,
    editor: &'judged PropertyEditor,
    owner: &'judged Owner<'provider>,
    removed: Vec<IndexEntry>,
    added: Vec<IndexEntry>,
    /// A unique definition's node updates, which `leave` replays.
    unique_updates: Vec<UniqueUpdate>,
    /// Every unique key touched, with its key node's `entry` values before
    /// the batch.
    unique_before: HashMap<String, UniqueEntries>,
}

/// `addValueKeys`: `encode(ValuePatternUtil.read(value, pattern))` — a
/// `HashSet` of the matching values in value order, then a `HashSet` of
/// their keys in that set's order — added to `keys` in its iteration
/// order. A binary or an empty property leaves `keys` as it was.
fn add_value_keys(
    keys: &mut NodeKeySet,
    property: &PropertyState,
    definition: &IndexDefinition,
) -> EditResult<()> {
    let values = values_of(property);
    if property.property_type == PropertyType::Binary || values.is_empty() {
        return Ok(());
    }
    let mut read = JavaHashSet::new();
    for value in values {
        let Some(text) = value.as_text() else {
            continue;
        };
        if definition
            .property
            .value_pattern
            .matches(&text, &definition.path)
            .map_err(|error| index_failure(&definition.path, &error))?
        {
            read.insert(text);
        }
    }
    let mut encoded = JavaHashSet::new();
    for value in read.iter() {
        encoded.insert(encode_key(value));
    }
    let keys = keys.get_or_insert_with(JavaHashSet::new);
    for key in encoded.iter() {
        keys.insert(key.to_owned());
    }
    Ok(())
}

/// `getPropertyNames()`: a singleton for one name, otherwise the
/// `HashSet` `SetUtils.toSet` makes of the definition's names.
fn property_names(definition: &IndexDefinition) -> Vec<String> {
    let names = &definition.property.property_names;
    if names.len() == 1 {
        return names.clone();
    }
    let mut set = JavaHashSet::new();
    for name in names {
        set.insert(name.clone());
    }
    set.iter().map(str::to_owned).collect()
}

/// `getMatchingKeys`: the keys of every indexed property of a state, in
/// the order of the definition's property names.
fn all_keys(node: &NodeState<'_>, definition: &IndexDefinition) -> EditResult<NodeKeySet> {
    let mut keys = None;
    for name in property_names(definition) {
        if name.starts_with(':') {
            continue;
        }
        if let Some(property) = node.property(&name)? {
            add_value_keys(&mut keys, &property, definition)?;
        }
    }
    Ok(keys)
}

/// The keys `PropertyIndexEditor` holds for a node the diff reports as
/// added (`afterKeys`): its indexed properties' keys in the order
/// `propertyAdded` reports them — the node's properties as
/// `getProperties` lists them — or, under a node-type predicate when a
/// type property is among them (a type change), `getMatchingKeys`'.
pub(super) fn added_keys(
    node: &NodeState<'_>,
    definition: &IndexDefinition,
    has_predicate: bool,
) -> EditResult<NodeKeySet> {
    let properties = node.properties()?;
    if has_predicate
        && properties
            .iter()
            .any(|property| property.name == "jcr:primaryType" || property.name == "jcr:mixinTypes")
    {
        return all_keys(node, definition);
    }
    let mut keys = None;
    for property in properties {
        if !property.name.starts_with(':')
            && definition.property.property_names.contains(&property.name)
        {
            add_value_keys(&mut keys, &property, definition)?;
        }
    }
    Ok(keys)
}

fn properties_of(state: Option<&NodeState<'_>>) -> Result<Vec<PropertyState>> {
    match state {
        Some(state) => state.properties(),
        None => Ok(Vec::new()),
    }
}

/// `UniqueEntryStoreStrategy.remove` on a replayed key node.
fn replay_remove(entries: &mut UniqueEntries, path: &str) {
    if let Some(values) = entries {
        if values.len() <= 1 {
            *entries = None;
        } else {
            values.retain(|value| value != path);
        }
    }
}

/// `UniqueEntryStoreStrategy.insert` on a replayed key node: the path,
/// then the earlier values not already listed.
fn replay_insert(entries: &mut UniqueEntries, path: &str) {
    let mut values = vec![path.to_owned()];
    for value in entries.take().unwrap_or_default() {
        if !values.contains(&value) {
            values.push(value);
        }
    }
    *entries = Some(values);
}

/// `checkUniquenessConstraints` of the root editor, over a unique
/// definition's node updates: replays them in the order the editors
/// `leave` from the key nodes' states before the batch, adding to
/// `keysToCheckForUniqueness` (a `HashSet`) every after key that already
/// exists when its node updates (`getExistingKeys`, itself a `HashSet`),
/// then returns `getFirstDuplicate`: the first key, in that set's
/// iteration order, with more than one `entry` value, and those values.
fn first_duplicate(
    mut updates: Vec<UniqueUpdate>,
    state: HashMap<String, UniqueEntries>,
) -> Option<(String, Vec<String>)> {
    updates.sort_by(|left, right| left.order.cmp(&right.order));
    first_duplicate_in_order(updates, state)
}

/// [`first_duplicate`] over updates already in the order the editors
/// `leave`.
pub(super) fn first_duplicate_in_order(
    updates: Vec<UniqueUpdate>,
    mut state: HashMap<String, UniqueEntries>,
) -> Option<(String, Vec<String>)> {
    let mut to_check = JavaHashSet::new();
    for update in updates {
        let mut existing = JavaHashSet::new();
        for key in &update.added {
            if state.get(key).is_some_and(Option::is_some) {
                existing.insert(key.clone());
            }
        }
        for key in existing.iter() {
            to_check.insert(key.to_owned());
        }
        for key in &update.removed {
            replay_remove(state.entry(key.clone()).or_default(), &update.path);
        }
        for key in &update.added {
            replay_insert(state.entry(key.clone()).or_default(), &update.path);
        }
    }
    to_check.iter().find_map(|key| match state.get(key) {
        Some(Some(entries)) if entries.len() > 1 => Some((key.to_owned(), entries.clone())),
        _ => None,
    })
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
            unique_updates: Vec::new(),
            unique_before: HashMap::new(),
        }
    }

    /// `PropertyIndexEditor`'s per-node key sets, built as the diff calls
    /// `propertyAdded`, `propertyChanged` and `propertyDeleted`: the type
    /// properties, then the after state's properties in template order,
    /// then the properties only the before state has.
    fn node_keys(&self, change: &NodeChange<'_>) -> EditResult<(NodeKeySet, NodeKeySet)> {
        let definition = &self.editor.definition;
        let predicate = &self.editor.predicate;
        let indexed = |name: &str| {
            !name.starts_with(':') && definition.property.property_names.iter().any(|n| n == name)
        };
        let mut before_keys: NodeKeySet = None;
        let mut after_keys: NodeKeySet = None;
        let mut type_changed = predicate.is_empty();
        let before_properties = properties_of(change.before.as_ref())?;
        let after_properties = properties_of(change.after.as_ref())?;
        for after in &after_properties {
            let before = before_properties
                .iter()
                .find(|before| before.name == after.name);
            if before == Some(after) {
                continue;
            }
            if after.name == "jcr:primaryType" || after.name == "jcr:mixinTypes" {
                type_changed = true;
            }
            if indexed(&after.name) {
                if let Some(before) = before {
                    add_value_keys(&mut before_keys, before, definition)?;
                }
                add_value_keys(&mut after_keys, after, definition)?;
            }
        }
        for before in &before_properties {
            if after_properties
                .iter()
                .any(|after| after.name == before.name)
            {
                continue;
            }
            if before.name == "jcr:primaryType" || before.name == "jcr:mixinTypes" {
                type_changed = true;
            }
            if indexed(&before.name) {
                add_value_keys(&mut before_keys, before, definition)?;
            }
        }
        if predicate.is_empty() {
            return Ok((before_keys, after_keys));
        }
        // `applyTypeRestrictions`.
        if type_changed {
            before_keys = match &change.before {
                Some(before) => all_keys(before, definition)?,
                None => None,
            };
            after_keys = match &change.after {
                Some(after) => all_keys(after, definition)?,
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
        // `sharedKeys`, removed from both sides; `HashSet.remove` keeps
        // the other keys' order.
        let common: Vec<String> = before
            .iter()
            .filter(|key| after.contains(key))
            .map(str::to_owned)
            .collect();
        for key in &common {
            before.remove(key);
            after.remove(key);
        }
        let before: Vec<String> = before.iter().map(str::to_owned).collect();
        let after: Vec<String> = after.iter().map(str::to_owned).collect();
        let unique = self.editor.definition.property.unique;
        let segments: Vec<&str> = self.judgement.segments.iter().map(String::as_str).collect();
        let absolute = self.owner.absolute(relative);
        if unique {
            for key in before.iter().chain(&after) {
                if !self.unique_before.contains_key(key) {
                    let entries =
                        storage::unique_key_entries(&mut cycle.tree, &segments, ":index", key)?;
                    self.unique_before.insert(key.clone(), entries);
                }
            }
        }
        for key in &before {
            storage::remove(&mut cycle.tree, &segments, ":index", key, relative, unique)?;
            self.removed.push(IndexEntry::new(key.clone(), &absolute));
        }
        for key in &after {
            storage::insert(&mut cycle.tree, &segments, ":index", key, relative, unique)?;
            self.added.push(IndexEntry::new(key.clone(), &absolute));
        }
        if unique && !(before.is_empty() && after.is_empty()) {
            self.unique_updates.push(UniqueUpdate {
                order: EventKey::leave(relative),
                path: relative.to_owned(),
                removed: before,
                added: after,
            });
        }
        Ok(())
    }

    /// The root editor's `leave`: `:index` exists, and no key of
    /// `keysToCheckForUniqueness` has two entries
    /// (`checkUniquenessConstraints`).
    pub(super) fn leave(self, cycle: &mut Cycle<'_, '_>) -> EditResult<()> {
        let segments: Vec<&str> = self.judgement.segments.iter().map(String::as_str).collect();
        storage::ensure(&mut cycle.tree, &segments, ":index")?;
        if let Some((key, entries)) = first_duplicate(self.unique_updates, self.unique_before) {
            return Err(uniqueness_violation(
                &self.judgement.index_path,
                &self.editor.definition.property.property_names,
                &key,
                &entries,
            ));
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

#[cfg(test)]
mod tests {
    use super::{EventKey, UniqueUpdate, first_duplicate};
    use std::collections::HashMap;

    fn update(path: &str, added: &[&str]) -> UniqueUpdate {
        UniqueUpdate {
            order: EventKey::leave(path),
            path: path.to_owned(),
            removed: Vec::new(),
            added: added.iter().map(|key| (*key).to_owned()).collect(),
        }
    }

    /// Two keys duplicated in one batch. Oak's `keysToCheckForUniqueness`
    /// is a `HashSet` of 16 buckets: "c" (hash 99) sits in bucket 3 and
    /// "b0" (hash 3086) in bucket 14, so `getFirstDuplicate` reports "c"
    /// although "b0" sorts first. "a" leaves before "b" (map hash 97 <
    /// 98), so "b"'s insert is the newest entry.
    #[test]
    fn the_first_duplicate_follows_the_java_hash_set_order() {
        let updates = vec![update("b", &["b0", "c"]), update("a", &["c", "b0"])];
        let (key, entries) = first_duplicate(updates, HashMap::new()).expect("a duplicate");
        assert_eq!(key, "c");
        assert_eq!(entries, ["b", "a"]);
    }

    /// A key that existed before the batch is checked at its first insert;
    /// a key moved from one node to another ends with one entry whichever
    /// node leaves first.
    #[test]
    fn a_moved_key_is_not_a_duplicate() {
        let mut before = HashMap::new();
        before.insert("k".to_owned(), Some(vec!["a".to_owned()]));
        let mut removal = update("a", &[]);
        removal.removed = vec!["k".to_owned()];
        let updates = vec![update("b", &["k"]), removal];
        assert_eq!(first_duplicate(updates, before), None);
    }

    /// A child leaves before its parent: the parent's insert is the newest.
    #[test]
    fn a_child_leaves_before_its_parent() {
        let updates = vec![update("a", &["k"]), update("a/b", &["k"])];
        let (key, entries) = first_duplicate(updates, HashMap::new()).expect("a duplicate");
        assert_eq!(key, "k");
        assert_eq!(entries, ["a", "a/b"]);
    }
}
