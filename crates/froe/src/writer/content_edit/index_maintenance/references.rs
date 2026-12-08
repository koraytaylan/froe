//! `ReferenceEditor`, incrementally (specification §4.5, §5.2): the
//! identifier-to-referrer mirrors under `:references` and
//! `:weakreferences`, and the referential-integrity check on removal.

use std::collections::{BTreeMap, BTreeSet};

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::PropertyType;
use crate::error::Result;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::node_types::value_text;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::EditTree;

use super::storage::{self, IndexEntry};
use super::{DefinitionDelta, Maintained};

/// The maps and sets `ReferenceEditor` shares across the whole diff.
#[derive(Default)]
pub(super) struct ReferenceChanges {
    removed_strong: BTreeMap<String, BTreeSet<String>>,
    added_strong: BTreeMap<String, BTreeSet<String>>,
    removed_weak: BTreeMap<String, BTreeSet<String>>,
    added_weak: BTreeMap<String, BTreeSet<String>>,
    removed_identifiers: BTreeSet<String>,
    added_identifiers: BTreeSet<String>,
}

fn texts(property: &PropertyState) -> Vec<String> {
    match &property.values {
        PropertyValues::Single(value) => vec![value_text(value)],
        PropertyValues::Multiple(values) => values.iter().map(value_text).collect(),
    }
}

fn properties(state: Option<&NodeState<'_>>) -> Result<Vec<PropertyState>> {
    match state {
        Some(state) => Ok(state
            .properties()?
            .into_iter()
            .filter(|property| !property.name.starts_with(':'))
            .collect()),
        None => Ok(Vec::new()),
    }
}

/// The strict `STRING` `jcr:uuid` of a node, as `childNodeAdded` and
/// `childNodeDeleted` read it.
fn identifier(state: &NodeState<'_>) -> Result<Option<String>> {
    Ok(crate::index::strict_string(state.property("jcr:uuid")?.as_ref()).map(str::to_owned))
}

impl ReferenceChanges {
    fn side(&mut self, property: &PropertyState, location: &str, removed: bool) {
        let path = if location.is_empty() {
            property.name.clone()
        } else {
            format!("{location}/{}", property.name)
        };
        let (strong, weak, identifiers) = if removed {
            (
                &mut self.removed_strong,
                &mut self.removed_weak,
                &mut self.removed_identifiers,
            )
        } else {
            (
                &mut self.added_strong,
                &mut self.added_weak,
                &mut self.added_identifiers,
            )
        };
        match property.property_type {
            PropertyType::Reference => {
                for value in texts(property) {
                    strong.entry(value).or_default().insert(path.clone());
                }
            }
            PropertyType::WeakReference => {
                for value in texts(property) {
                    weak.entry(value).or_default().insert(path.clone());
                }
            }
            _ => {}
        }
        if property.name == "jcr:uuid"
            && let Some(value) = texts(property).into_iter().next()
        {
            identifiers.insert(value);
        }
    }

    /// The editor's callbacks for one reported node.
    pub(super) fn collect(&mut self, change: &NodeChange<'_>) -> Result<()> {
        let location = change.path.as_str().trim_start_matches('/');
        let before = properties(change.before.as_ref())?;
        let after = properties(change.after.as_ref())?;
        for property in &before {
            if !after.iter().any(|new| new == property) {
                self.side(property, location, true);
            }
        }
        for property in &after {
            if !before.iter().any(|old| old == property) {
                self.side(property, location, false);
            }
        }
        match (&change.before, &change.after) {
            (None, Some(after)) => {
                if let Some(id) = identifier(after)? {
                    self.added_identifiers.insert(id);
                }
            }
            (Some(before), None) => {
                if let Some(id) = identifier(before)? {
                    self.removed_identifiers.insert(id);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The root `leave`: strong updates, the same-commit skip, the
    /// integrity check, then weak updates.
    pub(super) fn apply(
        &mut self,
        tree: &mut EditTree<'_>,
        segments: &[&str],
        maintained: &Maintained<'_>,
        delta: &mut DefinitionDelta,
    ) -> EditResult<()> {
        let mut added_strong = std::mem::take(&mut self.added_strong);
        for (uuid, removed) in std::mem::take(&mut self.removed_strong) {
            let added = added_strong.remove(&uuid).unwrap_or_default();
            update(
                tree,
                segments,
                ":references",
                &uuid,
                &added,
                &removed,
                delta,
            )?;
        }
        for (uuid, added) in added_strong {
            if self.removed_identifiers.contains(&uuid) {
                continue;
            }
            update(
                tree,
                segments,
                ":references",
                &uuid,
                &added,
                &BTreeSet::new(),
                delta,
            )?;
        }
        self.check_integrity(tree, segments, maintained)?;
        let mut added_weak = std::mem::take(&mut self.added_weak);
        for (uuid, removed) in std::mem::take(&mut self.removed_weak) {
            let added = added_weak.remove(&uuid).unwrap_or_default();
            update(
                tree,
                segments,
                ":weakreferences",
                &uuid,
                &added,
                &removed,
                delta,
            )?;
        }
        for (uuid, added) in added_weak {
            update(
                tree,
                segments,
                ":weakreferences",
                &uuid,
                &added,
                &BTreeSet::new(),
                delta,
            )?;
        }
        Ok(())
    }

    /// §5.2: refuse removing an identifier the strong index still lists.
    /// Conservative where Oak's count is approximate: a key node that
    /// exists, or any `entryCount`, refuses.
    fn check_integrity(
        &self,
        tree: &mut EditTree<'_>,
        segments: &[&str],
        maintained: &Maintained<'_>,
    ) -> EditResult<()> {
        let mut references: Vec<&str> = segments.to_vec();
        references.push(":references");
        if tree.node_at_segments(&references, false)?.is_none() {
            return Ok(());
        }
        let _ = &maintained.node;
        for id in self.removed_identifiers.difference(&self.added_identifiers) {
            let mut key = references.clone();
            key.push(id);
            if maintained
                .definition
                .entry_count
                .is_some_and(|count| count >= 0)
                || tree.node_at_segments(&key, false)?.is_some()
            {
                return Err(EditError::rule(
                    "ReferenceEditor",
                    maintained.definition.path.as_str(),
                    format!("constraint integrity 1: unable to delete referenced node {id}"),
                ));
            }
        }
        Ok(())
    }
}

fn update(
    tree: &mut EditTree<'_>,
    segments: &[&str],
    storage: &str,
    uuid: &str,
    added: &BTreeSet<String>,
    removed: &BTreeSet<String>,
    delta: &mut DefinitionDelta,
) -> EditResult<()> {
    for path in removed {
        storage::remove(tree, segments, storage, uuid, path, false)?;
        delta.removed.push(IndexEntry::new(
            uuid.to_owned(),
            &format!("{storage}:{path}"),
        ));
    }
    for path in added {
        storage::insert(tree, segments, storage, uuid, path, false)?;
        delta.added.push(IndexEntry::new(
            uuid.to_owned(),
            &format!("{storage}:{path}"),
        ));
    }
    Ok(())
}
