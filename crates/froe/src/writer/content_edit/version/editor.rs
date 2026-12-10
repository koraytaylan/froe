//! `VersionHook` over one commit (`write-versioning.md` §4.1, §4.3):
//! `VersionEditor` entering every changed node and its ancestors parent
//! first — creating or connecting histories, applying the read-only rule,
//! and turning a changed `jcr:isCheckedOut` or `jcr:baseVersion` into a
//! check-in, check-out or restore — then `VersionableCollector` and
//! `OrphanedVersionCleaner`.
//!
//! The diff is the commit's own (before against what the commit wrote);
//! every read of the after state and every write go through the hook's
//! overlay, as Oak's editor reads and writes its builder.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::content::node::NodeState;
use crate::error::Result;
use crate::writer::content_edit::changes::{NodeChange, for_each_node_change};
use crate::writer::content_edit::model::{ContentPath, OnParentVersion, TypedProperty};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::snapshot::{node_at, typed_property};
use crate::writer::content_edit::tree::ContentChange;

use super::opv::{EffectiveTypes, lookup_failure};
use super::storage::VersionWrites;
use super::storage::storage_root;
use super::view::{boolean_value, identifier_of_state, is_versionable_state, types_of};
use super::{
    BASE_VERSION, CheckedIn, CheckedInPolicy, IS_CHECKED_OUT, RESTORE_PREFIX,
    VERSION_PROPERTY_NAMES, is_in_version_storage, not_referenceable, single_text,
};

/// The lock properties the read-only rule lets through on add and delete.
const LOCK_PROPERTIES: [&str; 2] = ["jcr:lockOwner", "jcr:lockIsDeep"];

/// One commit, as the hooks see it.
pub(crate) struct Commit<'commit, 'provider> {
    /// What the states are read from.
    pub(crate) provider: &'provider dyn crate::content::provider::SegmentProvider,
    /// The content root before the commit.
    pub(crate) before: NodeState<'provider>,
    /// The content root the commit wrote, before any hook.
    pub(crate) after: NodeState<'provider>,
    /// What the commit wrote.
    pub(crate) changes: &'commit [ContentChange],
    /// The commit info's `jcr:copiedFrom` (§4.6).
    pub(crate) copied_from: Option<&'commit str>,
}

/// A node the editor enters.
struct Entered<'provider> {
    path: ContentPath,
    before: Option<NodeState<'provider>>,
    after: Option<NodeState<'provider>>,
}

/// The editor's state across the nodes of one commit.
struct Editor<'run, 'writes, 'provider> {
    writes: &'run mut VersionWrites<'writes, 'provider>,
    commit: &'run Commit<'run, 'provider>,
    policy: &'run mut CheckedInPolicy,
    /// Per entered path: the checked-in node that makes it read-only.
    read_only: HashMap<String, Option<CheckedIn>>,
}

/// Runs `VersionHook` over `commit`, writing into `writes`. Each of its
/// editor providers returns no editor when the commit's state has no
/// `/jcr:system/jcr:versionStorage`: the hook then does nothing.
pub(crate) fn run<'provider>(
    writes: &mut VersionWrites<'_, 'provider>,
    commit: &Commit<'_, 'provider>,
    policy: &mut CheckedInPolicy,
) -> EditResult<()> {
    if !writes.tree.exists(&storage_root())? {
        return Ok(());
    }
    let (entered, visited) = entered_nodes(commit)?;
    let mut editor = Editor {
        writes,
        commit,
        policy,
        read_only: HashMap::new(),
    };
    for node in &entered {
        editor.enter(node)?;
    }
    clean_orphans(editor.writes, &visited)
}

/// The nodes `VersionEditor` enters — every changed node and its
/// ancestors, hidden ones and version storage aside — parent first, and
/// every node the collector and cleaner visit.
fn entered_nodes<'provider>(
    commit: &Commit<'_, 'provider>,
) -> EditResult<(Vec<Entered<'provider>>, Vec<Entered<'provider>>)> {
    let mut nodes: BTreeMap<Vec<String>, Entered<'provider>> = BTreeMap::new();
    let provider = commit.provider;
    for_each_node_change(
        provider,
        commit.changes,
        |change: NodeChange<'provider>| -> EditResult<()> {
            let mut ancestor = change.path.parent();
            while let Some(path) = ancestor {
                ancestor = path.parent();
                let key = key_of(&path);
                if let std::collections::btree_map::Entry::Vacant(entry) = nodes.entry(key) {
                    entry.insert(Entered {
                        before: node_at(commit.before, &path)?,
                        after: node_at(commit.after, &path)?,
                        path,
                    });
                }
            }
            nodes.insert(
                key_of(&change.path),
                Entered {
                    path: change.path.clone(),
                    before: change.before,
                    after: change.after,
                },
            );
            Ok(())
        },
    )?;
    let mut entered = Vec::new();
    let mut visited = Vec::new();
    for (_, node) in nodes {
        let hidden = node.path.segments().any(|segment| segment.starts_with(':'));
        if hidden || is_in_version_storage(&node.path) {
            visited.push(node);
        } else {
            entered.push(Entered {
                path: node.path.clone(),
                before: node.before,
                after: node.after,
            });
            visited.push(node);
        }
    }
    Ok((entered, visited))
}

/// A path's segments, which order paths parent first.
fn key_of(path: &ContentPath) -> Vec<String> {
    path.segments().map(str::to_owned).collect()
}

impl<'provider> Editor<'_, '_, 'provider> {
    fn enter(&mut self, node: &Entered<'provider>) -> EditResult<()> {
        let path = &node.path;
        if let Some(after) = &node.after
            && is_versionable_state(&self.writes.registry, after)?
        {
            self.writes
                .get_or_create_history(path, self.commit.copied_from)?;
        }
        let read_only = self.read_only_of(node)?;
        self.read_only
            .insert(path.as_str().to_owned(), read_only.clone());
        self.properties(node, read_only.as_ref())
    }

    /// `isReadOnly`, with the checked-in node that makes it so.
    fn read_only_of(&self, node: &Entered<'provider>) -> EditResult<Option<CheckedIn>> {
        let path = &node.path;
        let versionable = match &node.after {
            Some(after) => is_versionable_state(&self.writes.registry, after)?,
            None => false,
        };
        if node.after.is_some() || versionable {
            let Some(checked_in) = self.was_checked_in(path)? else {
                return Ok(None);
            };
            if self.has_new_identifier(path)? || self.is_ignore_on_opv(path)? {
                return Ok(None);
            }
            return Ok(Some(checked_in));
        }
        let parent = path
            .parent()
            .and_then(|parent| self.read_only.get(parent.as_str()).cloned())
            .flatten();
        match parent {
            Some(checked_in) if !self.is_ignore_on_opv(path)? => Ok(Some(checked_in)),
            _ => Ok(None),
        }
    }

    /// `wasCheckedIn` (§1.3, commit walk): on the before state, the first
    /// node from `path` up carrying `jcr:isCheckedOut` decides.
    fn was_checked_in(&self, path: &ContentPath) -> EditResult<Option<CheckedIn>> {
        let mut current = Some(path.clone());
        while let Some(path) = current {
            if let Some(before) = node_at(self.commit.before, &path)?
                && let Some(flag) = before.property(IS_CHECKED_OUT)?
            {
                if boolean_value(&typed_property(flag)) {
                    return Ok(None);
                }
                let versionable = match node_at(self.commit.after, &path)? {
                    Some(after) => is_versionable_state(&self.writes.registry, &after)?,
                    None => false,
                };
                if !versionable {
                    return Ok(None);
                }
                return Ok(Some(CheckedIn {
                    identifier: identifier_of_state(&before)?,
                    path,
                }));
            }
            current = path.parent();
        }
        Ok(None)
    }

    /// `hasNewIdentifier`: the identifiers built from the before and after
    /// states differ.
    fn has_new_identifier(&self, path: &ContentPath) -> Result<bool> {
        Ok(identifier_in(self.commit.before, path)? != identifier_in(self.commit.after, path)?)
    }

    /// `isIgnoreOnOPV`: the node's definition by name, under its parent's
    /// after state, has `IGNORE`.
    fn is_ignore_on_opv(&self, path: &ContentPath) -> EditResult<bool> {
        let (Some(parent), Some(name)) = (path.parent(), path.name()) else {
            return Ok(false);
        };
        let Some(view) = self.writes.view(&parent)? else {
            return Err(lookup_failure(path.as_str(), "the parent is missing"));
        };
        let (primary, mixins) = types_of(self.writes.provider(), &view)?;
        let effective = EffectiveTypes::of(&self.writes.registry, primary.as_deref(), &mixins)?;
        let action = effective
            .child_action_by_name(path.as_str(), name)?
            .ok_or_else(|| {
                lookup_failure(
                    path.as_str(),
                    format!("No matching node definition found for {name}"),
                )
            })?;
        Ok(action == OnParentVersion::Ignore)
    }

    /// The property's action under the node's after state; a node the
    /// commit removed has no types and fails the lookup.
    fn property_opv(
        &self,
        path: &ContentPath,
        name: &str,
        multiple: bool,
    ) -> EditResult<OnParentVersion> {
        let missing = || {
            lookup_failure(
                path.as_str(),
                format!("No matching property definition found for {name}"),
            )
        };
        let Some(view) = self.writes.view(path)? else {
            return Err(missing());
        };
        let (primary, mixins) = types_of(self.writes.provider(), &view)?;
        if primary.is_none() {
            return Err(missing());
        }
        EffectiveTypes::of(&self.writes.registry, primary.as_deref(), &mixins)?
            .property_action(path.as_str(), name, multiple)?
            .ok_or_else(missing)
    }

    /// The read-only rule for one property: fails (or records) when the
    /// node is read-only and the property's action is not `IGNORE`. An
    /// `exempt` property — a lock property `propertyAdded` lets through —
    /// is let through only once its action is known, as `propertyAdded`
    /// asks `getOPV` first, which may fail.
    fn read_only_rule(
        &mut self,
        path: &ContentPath,
        read_only: Option<&CheckedIn>,
        (name, multiple, exempt): (&str, bool, bool),
        details: String,
    ) -> EditResult<()> {
        let Some(checked_in_node) = read_only else {
            return Ok(());
        };
        let action = match self.property_opv(path, name, multiple) {
            Ok(action) => action,
            Err(_) if self.policy.collects() => {
                return self
                    .policy
                    .fail("OakVersion0000", path, checked_in_node, details);
            }
            Err(failure) => return Err(failure),
        };
        if action == OnParentVersion::Ignore || exempt {
            return Ok(());
        }
        // `CommitFailedException(VERSION, 1, …)`.
        self.policy
            .fail("OakVersion0001", path, checked_in_node, details)
    }

    /// The property callbacks for one node, hidden properties aside.
    fn properties(
        &mut self,
        node: &Entered<'provider>,
        read_only: Option<&CheckedIn>,
    ) -> EditResult<()> {
        let path = &node.path;
        let before = properties_of(node.before.as_ref())?;
        let after = properties_of(node.after.as_ref())?;
        let versionable = match &node.after {
            Some(state) => is_versionable_state(&self.writes.registry, state)?,
            None => false,
        };
        let moved = node.before.is_some()
            && !before.contains_key(":source-path")
            && after.contains_key(":source-path");
        for (name, value) in &after {
            if name.starts_with(':') {
                continue;
            }
            match before.get(name) {
                // `propertyAdded`: `getOPV`, then the lock properties'
                // exemption ("JCR allows to put a lock on a checked in
                // node").
                None => {
                    self.read_only_rule(
                        path,
                        read_only,
                        (
                            name,
                            value.is_multiple(),
                            LOCK_PROPERTIES.contains(&name.as_str()),
                        ),
                        format!("Cannot add property {name} on checked in node"),
                    )?;
                }
                Some(old) if old == value => {}
                Some(_) if versionable => {
                    self.changed_on_versionable(path, read_only, name, value, moved)?;
                }
                Some(_) => {
                    if VERSION_PROPERTY_NAMES.contains(&name.as_str()) {
                        continue;
                    }
                    self.read_only_rule(
                        path,
                        read_only,
                        (name, value.is_multiple(), false),
                        format!("Cannot change property {name} on checked in node"),
                    )?;
                }
            }
        }
        for (name, value) in &before {
            if name.starts_with(':')
                || after.contains_key(name)
                || VERSION_PROPERTY_NAMES.contains(&name.as_str())
                || LOCK_PROPERTIES.contains(&name.as_str())
            {
                continue;
            }
            // `propertyDeleted`'s message names no property.
            self.read_only_rule(
                path,
                read_only,
                (name, value.is_multiple(), false),
                "Cannot delete property on checked in node".to_owned(),
            )?;
        }
        Ok(())
    }

    /// `propertyChanged` on a versionable node.
    fn changed_on_versionable(
        &mut self,
        path: &ContentPath,
        read_only: Option<&CheckedIn>,
        name: &str,
        value: &TypedProperty,
        moved: bool,
    ) -> EditResult<()> {
        if name == IS_CHECKED_OUT {
            return if self.was_checked_in(path)?.is_some() {
                self.writes.checkout(path)
            } else {
                self.writes.checkin(path)
            };
        }
        if name == BASE_VERSION {
            if moved {
                return Ok(());
            }
            let text = single_text(value).unwrap_or_default();
            let identifier = text
                .strip_prefix(RESTORE_PREFIX)
                .unwrap_or(&text)
                .to_owned();
            self.writes
                .set(path, BASE_VERSION, Some(super::reference(&identifier)))?;
            return self.writes.restore(path, &identifier);
        }
        if VERSION_PROPERTY_NAMES.contains(&name) {
            if moved {
                return Ok(());
            }
            return Err(EditError::rule(
                "OakConstraint0100",
                path.as_str(),
                format!("Property is protected: {name}"),
            ));
        }
        self.read_only_rule(
            path,
            read_only,
            (name, value.is_multiple(), false),
            format!("Cannot change property {name} on checked in node"),
        )
    }
}

/// A stored node's properties by name; none for an absent node.
fn properties_of(node: Option<&NodeState<'_>>) -> Result<BTreeMap<String, TypedProperty>> {
    let Some(node) = node else {
        return Ok(BTreeMap::new());
    };
    Ok(node
        .properties()?
        .into_iter()
        .map(|property| (property.name.clone(), typed_property(property)))
        .collect())
}

/// `VersionEditor`'s identifier of the node at `path` in the state rooted
/// at `root`: its own `jcr:uuid`, else its parent's and its name — for a
/// missing node too.
fn identifier_in(root: NodeState<'_>, path: &ContentPath) -> Result<String> {
    let mut current = Some(root);
    let mut identifier = identifier_of_state(&root)?.unwrap_or_default();
    for segment in path.segments() {
        current = match current {
            Some(node) => node.child_node(segment)?,
            None => None,
        };
        identifier = match current
            .as_ref()
            .map(identifier_of_state)
            .transpose()?
            .flatten()
        {
            Some(own) => own,
            None => format!("{identifier}/{segment}"),
        };
    }
    Ok(identifier)
}

/// `VersionableCollector` and `OrphanedVersionCleaner` (§4.3): a node
/// versionable before and not after at its path, whose identifier no
/// versionable node after carries, loses its history when it is empty.
/// Both read `uuidFromNode`, so a versionable node they visit without
/// `jcr:uuid` fails the commit.
fn clean_orphans(writes: &mut VersionWrites<'_, '_>, visited: &[Entered<'_>]) -> EditResult<()> {
    let mut collected = BTreeSet::new();
    for node in visited {
        if let Some(after) = &node.after
            && is_versionable_state(&writes.registry, after)?
        {
            let identifier =
                identifier_of_state(after)?.ok_or_else(|| not_referenceable(&node.path))?;
            collected.insert(identifier);
        }
    }
    for node in visited {
        let Some(before) = &node.before else {
            continue;
        };
        if !is_versionable_state(&writes.registry, before)? {
            continue;
        }
        let versionable_after = match &node.after {
            Some(after) => is_versionable_state(&writes.registry, after)?,
            None => false,
        };
        if versionable_after {
            continue;
        }
        let identifier =
            identifier_of_state(before)?.ok_or_else(|| not_referenceable(&node.path))?;
        if !collected.contains(&identifier) {
            writes.remove_empty_history(&node.path, &identifier)?;
        }
    }
    Ok(())
}
