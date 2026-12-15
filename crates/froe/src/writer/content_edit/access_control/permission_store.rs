//! `PermissionHook` (`write-access-control.md` §3): the permission store
//! under `/jcr:system/rep:permissionStore/default`, derived in the commit
//! from the diff of every ACL — added, changed or removed, alone or inside
//! a moved, copied or removed subtree.
//!
//! The hook runs after every validator and after `IndexUpdate`, so what it
//! writes is never validated or indexed (§3.7). The diff never descends
//! into an ACL: each is one [`Editor`]. `deleted` editors remove their
//! principals' entries first, then `modified` ones write theirs, each map
//! in Java `HashMap` order.
//!
//! Both orders that decide a result are Oak's own and deterministic: the
//! diff reports children in the segment store's map order (so of two
//! removals put under the key `""` — the root's policy and the repository
//! policy losing entries together — the later one is kept), and a hash
//! node's collision children are enumerated in its map order, or, for a
//! node this hook promoted, in the Java `HashMap` order of the children it
//! re-attached.

use std::collections::{HashMap, HashSet};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::hashing::utf16_string_hash;
use crate::java_hash::JavaHashMap;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::snapshot::node_at;
use crate::writer::content_edit::tree::access_control::{PolicyNode, child_for_rewrite, rewrite};
use crate::writer::content_edit::tree::internal::{present_child_names_at, property_at};
use crate::writer::content_edit::tree::{EditTree, EditedChild, detach_child, set_property};

use super::diff::{Descend, DiffNode, walk};
use super::privileges::{PrivilegeBits, Privileges};
use super::restrictions::{self, PolicyLevel, Restrictions};
use super::{
    ACE_TYPE, ACL_TYPE, GRANT_TYPE, Item, PRINCIPAL_NAME, PRIVILEGES, REPOSITORY_POLICY,
    RESTRICTIONS, escape_illegal_jcr_characters, refusal,
};

/// The permission root's segments below the content root (§1.3).
const PERMISSION_ROOT: [&str; 3] = ["jcr:system", "rep:permissionStore", "default"];

/// `rep:PermissionStore`.
const STORE_TYPE: &str = "rep:PermissionStore";
/// `rep:Permissions`.
const ENTRY_TYPE: &str = "rep:Permissions";
/// `REP_ACCESS_CONTROLLED_PATH`.
const ACCESS_CONTROLLED_PATH: &str = "rep:accessControlledPath";
/// `REP_NUM_PERMISSIONS`.
const NUM_PERMISSIONS: &str = "rep:numPermissions";

/// What the hook did to one principal's entries for one path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionChange {
    /// Whether the entries were written or removed.
    pub kind: PermissionChangeKind,
    /// The principal, escaped as its node under the permission root is
    /// named.
    pub principal: String,
    /// The access-controlled path; empty for the repository level.
    pub path: String,
    /// How many entries were written; 0 for a removal.
    pub entries: usize,
}

/// The kind of a [`PermissionChange`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionChangeKind {
    /// `updatePermissionEntries`: the principal's entries at the path
    /// rewritten.
    Written,
    /// `removePermissionEntries`: the principal's entries at the path
    /// removed.
    Removed,
}

impl PermissionChangeKind {
    /// The kind's name in reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            PermissionChangeKind::Written => "written",
            PermissionChangeKind::Removed => "removed",
        }
    }
}

/// One `AcEntry`: the entry's position among all ACEs of its ACL.
#[derive(Clone, Debug)]
struct AccessControlEntry {
    index: usize,
    allow: bool,
    bits: PrivilegeBits,
    restrictions: Restrictions,
}

/// `PermissionStoreEditor`: one ACL's entries by escaped principal.
struct Editor {
    access_controlled_path: String,
    node_name: String,
    entries: JavaHashMap<Vec<AccessControlEntry>>,
}

/// What the diff collected.
#[derive(Default)]
struct Collected {
    modified: JavaHashMap<Editor>,
    deleted: JavaHashMap<Editor>,
}

/// The hook's writes over the content root `after_root` of `head`, and
/// what they did; `None` when no ACL changed.
pub(crate) fn permission_hook(
    provider: &dyn SegmentProvider,
    head: RecordIdentifier,
    before_root: RecordIdentifier,
    after_root: RecordIdentifier,
) -> EditResult<Option<(EditTree<'_>, Vec<PermissionChange>)>> {
    let before = NodeState::new(provider, before_root);
    let after = NodeState::new(provider, after_root);
    let registry = NodeTypeRegistry::new(&after)?;
    let privileges = Privileges::of_root(&after)?;
    let reader = Reader {
        registry: &registry,
        privileges: &privileges,
    };
    let collected = reader.collect(before, after)?;
    let has_entries = |map: &JavaHashMap<Editor>| {
        map.iter()
            .any(|(_, editor)| editor.entries.iter().next().is_some())
    };
    if !has_entries(&collected.modified) && !has_entries(&collected.deleted) {
        return Ok(None);
    }
    if node_at(after, &permission_root_path())?.is_none() {
        return Err(refusal(
            "R-ac-workspace",
            "/jcr:system/rep:permissionStore/default",
            "the permission root of workspace default does not exist: PermissionHook fails",
        ));
    }
    let mut store = Store {
        tree: EditTree::over_root(provider, head, after_root)?,
        after,
        privileges: &privileges,
        changes: Vec::new(),
        promoted: HashMap::new(),
    };
    for (_, editor) in collected.deleted.iter() {
        store.remove_entries(editor)?;
    }
    for (_, editor) in collected.modified.iter() {
        store.update_entries(editor)?;
    }
    Ok(Some((store.tree, store.changes)))
}

fn permission_root_path() -> ContentPath {
    ContentPath::parse("/jcr:system/rep:permissionStore/default")
        .unwrap_or_else(|_| unreachable!("a valid path"))
}

/// Reads ACLs into editors with the after state's registry and bits.
struct Reader<'state, 'provider> {
    registry: &'state NodeTypeRegistry<'provider>,
    privileges: &'state Privileges,
}

impl Reader<'_, '_> {
    /// `processCommit`'s diff (§3.1).
    fn collect(&self, before: NodeState<'_>, after: NodeState<'_>) -> EditResult<Collected> {
        let mut collected = Collected::default();
        walk(before, after, |node| self.visit(node, &mut collected))?;
        Ok(collected)
    }

    fn visit(&self, node: &DiffNode<'_>, collected: &mut Collected) -> EditResult<Descend> {
        let (Some(parent), Some(name)) = (node.path.parent(), node.path.name()) else {
            return Ok(Descend::Into);
        };
        let parent_path = if parent.is_root() {
            String::new()
        } else {
            parent.as_str().to_owned()
        };
        let is_acl = |state: &Option<NodeState<'_>>| -> EditResult<bool> {
            match state {
                Some(state) => Ok(Item::of_state(state)?.is_of_type(self.registry, ACL_TYPE)?),
                None => Ok(false),
            }
        };
        let (before_acl, after_acl) = (is_acl(&node.before)?, is_acl(&node.after)?);
        match (&node.before, &node.after) {
            (_, Some(after)) if after_acl => {
                let modified = self.editor(&parent_path, name, after)?;
                if before_acl && let Some(before) = &node.before {
                    let mut lost = self.editor(&parent_path, name, before)?;
                    let kept: Vec<String> = modified.entries.keys().map(str::to_owned).collect();
                    for principal in kept {
                        lost.entries.remove(&principal);
                    }
                    if lost.entries.iter().next().is_some() {
                        put_deleted(collected, parent_path.clone(), lost);
                    }
                }
                collected
                    .modified
                    .insert(modified.access_controlled_path.clone(), modified);
                Ok(Descend::Skip)
            }
            (Some(before), _) if before_acl => {
                let deleted = self.editor(&parent_path, name, before)?;
                put_deleted(collected, deleted.access_controlled_path.clone(), deleted);
                Ok(Descend::Skip)
            }
            _ => Ok(Descend::Into),
        }
    }

    /// `new PermissionStoreEditor(parentPath, name, node, …)` (§3.2).
    fn editor(&self, parent_path: &str, name: &str, acl: &NodeState<'_>) -> EditResult<Editor> {
        let access_controlled_path = if name == REPOSITORY_POLICY {
            String::new()
        } else if parent_path.is_empty() {
            "/".to_owned()
        } else {
            parent_path.to_owned()
        };
        let level = if access_controlled_path.is_empty() {
            PolicyLevel::Repository
        } else {
            PolicyLevel::Node
        };
        let mut entries: JavaHashMap<Vec<AccessControlEntry>> = JavaHashMap::new();
        let mut index = 0;
        for child_name in ordered_child_names(acl)? {
            let Some(child) = acl.child_node(&child_name)? else {
                continue;
            };
            let entry_node = Item::of_state(&child)?;
            if !entry_node.is_of_type(self.registry, ACE_TYPE)? {
                continue;
            }
            let Some(principal) = entry_node.text(PRINCIPAL_NAME) else {
                return Err(refusal(
                    "R-ac-api",
                    format!("{access_controlled_path}/{child_name}"),
                    "an entry without rep:principalName: PermissionHook fails on it",
                ));
            };
            let restriction_properties = match child.child_node(RESTRICTIONS)? {
                Some(node) => Item::of_state(&node)?.properties,
                None => entry_node.properties.clone(),
            };
            let names = entry_node.texts(PRIVILEGES);
            let entry = AccessControlEntry {
                index,
                allow: entry_node.is_of_type(self.registry, GRANT_TYPE)?,
                bits: self.privileges.bits(names.iter().map(String::as_str)),
                restrictions: restrictions::read(level, &restriction_properties),
            };
            let key = escape_illegal_jcr_characters(&principal);
            match entries.get_mut(&key) {
                Some(list) => list.push(entry),
                None => {
                    entries.insert(key, vec![entry]);
                }
            }
            index += 1;
        }
        Ok(Editor {
            node_name: utf16_string_hash(&access_controlled_path).to_string(),
            access_controlled_path,
            entries,
        })
    }
}

/// `deleted.put(key, editor)`: a second put under one key replaces the
/// first in place.
fn put_deleted(collected: &mut Collected, key: String, editor: Editor) {
    collected.deleted.insert(key, editor);
}

/// The ACL's `:childOrder` names, each once, then — when it has more
/// children than that — every other child in enumeration order.
fn ordered_child_names(acl: &NodeState<'_>) -> EditResult<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(order) = acl.property(crate::writer::content_edit::tree::CHILD_ORDER)? {
        for value in crate::writer::content_edit::snapshot::typed_property(order).values() {
            if let Some(name) = super::value_text(value)
                && seen.insert(name.clone())
            {
                names.push(name);
            }
        }
    }
    let children = acl.child_node_entries()?;
    if children.len() > names.len() {
        for (name, _) in children {
            if seen.insert(name.clone()) {
                names.push(name);
            }
        }
    }
    Ok(names)
}

/// The permission store being written.
struct Store<'state, 'provider> {
    tree: EditTree<'provider>,
    /// The state handed to the hook, which `isNew` compares against.
    after: NodeState<'provider>,
    privileges: &'state Privileges,
    changes: Vec<PermissionChange>,
    /// The hash nodes this hook replaced by a promoted collision child,
    /// with the collision children it re-attached below it, in order.
    promoted: HashMap<Vec<String>, Vec<String>>,
}

impl Store<'_, '_> {
    fn segments(path: &[String]) -> Vec<&str> {
        path.iter().map(String::as_str).collect()
    }

    fn principal_path(principal: &str) -> Vec<String> {
        PERMISSION_ROOT
            .iter()
            .map(|segment| (*segment).to_owned())
            .chain(std::iter::once(principal.to_owned()))
            .collect()
    }

    fn exists(&mut self, path: &[String]) -> EditResult<bool> {
        Ok(self
            .tree
            .node_at_segments(&Self::segments(path), false)?
            .is_some())
    }

    /// `isNew`: the node did not exist in the state handed to the hook.
    fn is_new(&self, path: &[String]) -> EditResult<bool> {
        let mut node = Some(self.after);
        for segment in path {
            node = match node {
                Some(state) => state.child_node(segment)?,
                None => None,
            };
        }
        Ok(node.is_none())
    }

    fn property_text(&mut self, path: &[String], name: &str) -> EditResult<Option<String>> {
        Ok(property_at(&mut self.tree, path, name)?
            .and_then(|property| property.values().first().and_then(super::value_text)))
    }

    /// The node at `path`, created when missing, typed
    /// `rep:PermissionStore` when it has no primary type.
    fn ensure_store_node(&mut self, path: &[String]) -> EditResult<()> {
        let provider = self.tree.provider();
        if let Some(node) = self.tree.node_at_segments(&Self::segments(path), true)?
            && crate::writer::content_edit::tree::primary_type_of(provider, node)?.is_none()
        {
            crate::writer::content_edit::tree::set_primary_type_of(provider, node, STORE_TYPE)?;
        }
        Ok(())
    }

    fn set(&mut self, path: &[String], name: &str, value: Option<TypedProperty>) -> EditResult<()> {
        let provider = self.tree.provider();
        if let Some(node) = self.tree.node_at_segments(&Self::segments(path), false)? {
            set_property(provider, node, name, value)?;
        }
        Ok(())
    }

    /// The collision children of the hash node at `path`, in the order
    /// `getChildNodeNames()` enumerates them: the stored map's order (a
    /// child removed in this hook dropped), or — for a node this hook
    /// promoted — the base's own children first and then the re-attached
    /// ones in the Java `HashMap` order of `ModifiedNodeState`'s map.
    fn collision_children(&mut self, path: &[String]) -> EditResult<Vec<String>> {
        let present: Vec<String> = present_child_names_at(&mut self.tree, path)?
            .into_iter()
            .filter(|name| name.starts_with('c'))
            .collect();
        let Some(attached) = self.promoted.get(path) else {
            return Ok(present);
        };
        let mut order: JavaHashMap<()> = JavaHashMap::new();
        for name in attached {
            order.insert(name.clone(), ());
        }
        let attached: Vec<String> = order.keys().map(str::to_owned).collect();
        let mut names: Vec<String> = present
            .iter()
            .filter(|name| !attached.contains(name))
            .cloned()
            .collect();
        names.extend(attached.into_iter().filter(|name| present.contains(name)));
        Ok(names)
    }

    /// `updatePermissionEntries` (§3.4).
    fn update_entries(&mut self, editor: &Editor) -> EditResult<()> {
        let acp = editor.access_controlled_path.clone();
        for (principal, entries) in editor.entries.iter() {
            let principal_path = Self::principal_path(principal);
            self.ensure_store_node(&principal_path)?;
            let mut parent = principal_path.clone();
            parent.push(editor.node_name.clone());
            self.ensure_store_node(&parent)?;
            match self.property_text(&parent, ACCESS_CONTROLLED_PATH)? {
                Some(existing) if existing == acp => {}
                Some(_) => {
                    parent = self.collision_child(&parent, &acp)?;
                    self.set(&parent, ACCESS_CONTROLLED_PATH, Some(string(&acp)))?;
                }
                None => self.set(&parent, ACCESS_CONTROLLED_PATH, Some(string(&acp)))?,
            }
            self.write_entries(&parent, entries)?;
            if self.is_new(&parent)? {
                self.update_count(&principal_path, 1)?;
            }
            self.changes.push(PermissionChange {
                kind: PermissionChangeKind::Written,
                principal: principal.to_owned(),
                path: acp.clone(),
                entries: entries.len(),
            });
        }
        Ok(())
    }

    /// The collision child of `hash_node` for `acp`: the existing one, or
    /// a new `c<k>` with the first free `k` from the number of collision
    /// children.
    fn collision_child(&mut self, hash_node: &[String], acp: &str) -> EditResult<Vec<String>> {
        let children = self.collision_children(hash_node)?;
        for name in &children {
            let mut path = hash_node.to_vec();
            path.push(name.clone());
            if self
                .property_text(&path, ACCESS_CONTROLLED_PATH)?
                .as_deref()
                == Some(acp)
            {
                return Ok(path);
            }
        }
        let mut index = children.len();
        loop {
            let mut path = hash_node.to_vec();
            path.push(format!("c{index}"));
            if !self.exists(&path)? {
                self.ensure_store_node(&path)?;
                return Ok(path);
            }
            index += 1;
        }
    }

    /// `updateEntries`: every non-collision child replaced by the entries.
    fn write_entries(
        &mut self,
        parent: &[String],
        entries: &[AccessControlEntry],
    ) -> EditResult<()> {
        let provider = self.tree.provider();
        let wanted: Vec<(String, PolicyNode)> = entries
            .iter()
            .map(|entry| (entry.index.to_string(), self.entry_node(entry)))
            .collect();
        let Some(node) = self.tree.node_at_segments(&Self::segments(parent), false)? else {
            return Ok(());
        };
        for name in crate::writer::content_edit::tree::present_child_names(provider, node)? {
            if !name.starts_with('c') && !wanted.iter().any(|(wanted, _)| *wanted == name) {
                detach_child(provider, node, &name)?;
            }
        }
        for (name, content) in &wanted {
            rewrite(provider, child_for_rewrite(provider, node, name)?, content)?;
        }
        Ok(())
    }

    /// `AcEntry.writeToPermissionStore`.
    fn entry_node(&self, entry: &AccessControlEntry) -> PolicyNode {
        let mut properties = vec![
            (
                "rep:isAllow".to_owned(),
                TypedProperty::single(TypedValue::Boolean(entry.allow)),
            ),
            (
                PRIVILEGES.to_owned(),
                self.privileges.store_value(&entry.bits),
            ),
        ];
        properties.extend(
            entry
                .restrictions
                .iter()
                .map(|(name, property)| (name.clone(), property.clone())),
        );
        PolicyNode {
            primary_type: ENTRY_TYPE.to_owned(),
            properties,
            children: Vec::new(),
        }
    }

    /// `removePermissionEntries` (§3.5).
    fn remove_entries(&mut self, editor: &Editor) -> EditResult<()> {
        let acp = editor.access_controlled_path.clone();
        for (principal, _) in editor.entries.iter() {
            let principal_path = Self::principal_path(principal);
            if !self.exists(&principal_path)? {
                continue;
            }
            let mut hash_node = principal_path.clone();
            hash_node.push(editor.node_name.clone());
            if !self.exists(&hash_node)? {
                continue;
            }
            let removed = if self
                .property_text(&hash_node, ACCESS_CONTROLLED_PATH)?
                .as_deref()
                == Some(acp.as_str())
            {
                self.remove_hash_node(&principal_path, &editor.node_name)?;
                true
            } else {
                let mut removed = false;
                for name in self.collision_children(&hash_node)? {
                    let mut path = hash_node.clone();
                    path.push(name.clone());
                    if self
                        .property_text(&path, ACCESS_CONTROLLED_PATH)?
                        .as_deref()
                        == Some(acp.as_str())
                    {
                        self.remove_child(&hash_node, &name)?;
                        removed = true;
                    }
                }
                removed
            };
            if removed {
                self.update_count(&principal_path, -1)?;
                self.changes.push(PermissionChange {
                    kind: PermissionChangeKind::Removed,
                    principal: principal.to_owned(),
                    path: acp.clone(),
                    entries: 0,
                });
            }
        }
        Ok(())
    }

    /// The hash node removed, or — when it has collision children — the
    /// first of them promoted in its place, every other one re-attached
    /// below it (`removePermissionEntries`).
    fn remove_hash_node(&mut self, principal_path: &[String], node_name: &str) -> EditResult<()> {
        let mut hash_node = principal_path.to_vec();
        hash_node.push(node_name.to_owned());
        let collisions = self.collision_children(&hash_node)?;
        let provider = self.tree.provider();
        let Some(principal) = self
            .tree
            .node_at_segments(&Self::segments(principal_path), false)?
        else {
            return Ok(());
        };
        let Some(mut removed) = detach_child(provider, principal, node_name)? else {
            return Ok(());
        };
        if let Some((first, others)) = collisions.split_first()
            && let Some(mut promoted) = detach_child(provider, &mut removed, first)?
        {
            promoted.placed = true;
            for other in others {
                if let Some(mut attached) = detach_child(provider, &mut removed, other)? {
                    attached.placed = true;
                    promoted
                        .children
                        .insert(other.clone(), EditedChild::Present(Box::new(attached)));
                }
            }
            principal.children.insert(
                node_name.to_owned(),
                EditedChild::Present(Box::new(promoted)),
            );
            self.promoted.insert(hash_node, others.to_vec());
        }
        Ok(())
    }

    fn remove_child(&mut self, parent: &[String], name: &str) -> EditResult<()> {
        let provider = self.tree.provider();
        if let Some(node) = self.tree.node_at_segments(&Self::segments(parent), false)? {
            detach_child(provider, node, name)?;
        }
        Ok(())
    }

    /// `updateNumEntries` on the principal node.
    fn update_count(&mut self, principal_path: &[String], delta: i64) -> EditResult<()> {
        let is_new = self.is_new(principal_path)?;
        let current = property_at(&mut self.tree, principal_path, NUM_PERMISSIONS)?;
        if current.is_none() && !is_new {
            return Ok(());
        }
        let count = current
            .and_then(|property| match property.values().first() {
                Some(TypedValue::Long(count)) => Some(*count),
                _ => None,
            })
            .unwrap_or(0)
            + delta;
        let value = (count >= 0).then(|| TypedProperty::single(TypedValue::Long(count)));
        self.set(principal_path, NUM_PERMISSIONS, value)
    }
}

fn string(text: &str) -> TypedProperty {
    TypedProperty::single(TypedValue::String(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::time::Instant;

    use crate::writer::content_edit::fixture::{Node, node, standard_types, store};

    use super::ordered_child_names;

    #[test]
    fn ordered_child_names_deduplicates_order_and_appends_unlisted_wide_node() {
        let mut acl_node = Node::typed("nt:unstructured");
        for i in 0..20_000 {
            acl_node = acl_node.child(&format!("c{i:05}"), Node::typed("nt:folder"));
        }
        let mut listed: Vec<String> = (0..15_000).rev().map(|i| format!("c{i:05}")).collect();
        // Inject duplicates in :childOrder to verify first-seen deduplication.
        listed.push("c00000".to_owned());
        listed.push("c14999".to_owned());
        let listed_refs: Vec<&str> = listed.iter().map(String::as_str).collect();
        acl_node = acl_node.names(":childOrder", &listed_refs);

        let (segments, head) = store(&standard_types(), vec![("acl", acl_node)]);
        let acl = node(&segments, head, "/acl").unwrap();

        let listed_set: HashSet<String> = (0..15_000).map(|i| format!("c{i:05}")).collect();
        let mut expected: Vec<String> = (0..15_000).rev().map(|i| format!("c{i:05}")).collect();
        let expected_unlisted: Vec<String> = acl
            .child_node_entries()
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| !listed_set.contains(name))
            .collect();
        expected.extend(expected_unlisted);

        let start = Instant::now();
        let actual = ordered_child_names(&acl).unwrap();
        let elapsed = start.elapsed();

        assert_eq!(actual, expected);
        assert_eq!(actual.len(), 20_000);
        assert!(
            elapsed.as_secs_f64() < 2.0,
            "20_000-entry permission_store::ordered_child_names took too long: {elapsed:?}"
        );
    }

    #[test]
    fn ordered_child_names_skips_child_scan_when_listed_count_reaches_child_count() {
        let acl_node = Node::typed("nt:unstructured")
            .child("a", Node::typed("nt:folder"))
            .child("b", Node::typed("nt:folder"))
            .names(":childOrder", &["b", "b", "stale"]);
        let (segments, head) = store(&standard_types(), vec![("acl", acl_node)]);
        let acl = node(&segments, head, "/acl").unwrap();

        assert_eq!(ordered_child_names(&acl).unwrap(), ["b", "stale"]);
    }
}
