//! The registries' commit hooks over one commit (§2.2, §3.3–§3.4, §4.3–
//! §4.4): what each reads from the commit's before and after content
//! roots, and the overlays carrying what each writes. The pipeline writes
//! the overlays and runs the hooks in Oak's order: type compilation, then
//! the validators (with the scan), the namespace data, `IndexUpdate`, and
//! `JcrAllCommitHook` last.

use std::collections::{BTreeMap, BTreeSet};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::node_types::{DefinitionOrders, NodeTypeRegistry};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::EditTree;

use super::compile::{Compilation, java_order};
use super::memory::{MemoryNode, lay_over};
use super::{namespaces, privileges, scan, system_node, type_diff};

/// The type nodes a commit added, changed or removed, as
/// `TypeRegistration` records them.
#[derive(Default)]
pub(crate) struct TypeChanges {
    changed: BTreeSet<String>,
    removed: BTreeSet<String>,
    any: bool,
}

impl TypeChanges {
    /// Diffs `jcr:nodeTypes` of the two content roots.
    pub(crate) fn between(before: &NodeState<'_>, after: &NodeState<'_>) -> EditResult<Self> {
        let mut changes = Self::default();
        let before_types = system_node(before, "jcr:nodeTypes")?;
        let after_types = system_node(after, "jcr:nodeTypes")?;
        if before_types.map(|node| node.record_identifier())
            == after_types.map(|node| node.record_identifier())
        {
            return Ok(changes);
        }
        let before_entries = match &before_types {
            Some(types) => types.child_node_entries()?,
            None => Vec::new(),
        };
        let after_entries = match &after_types {
            Some(types) => types.child_node_entries()?,
            None => Vec::new(),
        };
        for (name, node) in &after_entries {
            match before_entries.iter().find(|(old, _)| old == name) {
                None => changes.any = true,
                Some((_, old)) => {
                    if old.record_identifier() != node.record_identifier()
                        && MemoryNode::read(old)? != MemoryNode::read(node)?
                    {
                        changes.changed.insert(name.clone());
                        changes.any = true;
                    }
                }
            }
        }
        for (name, _) in &before_entries {
            if after_entries.iter().all(|(new, _)| new != name) {
                changes.removed.insert(name.clone());
                changes.any = true;
            }
        }
        Ok(changes)
    }

    /// Whether `TypeRegistration.apply` runs.
    pub(crate) fn any(&self) -> bool {
        self.any
    }

    /// `getModifiedTypes` when one of them is not a trivial change (so
    /// the repository is scanned), `None` otherwise.
    pub(crate) fn scanned_types(
        &self,
        before: &NodeState<'_>,
        after: &NodeState<'_>,
    ) -> EditResult<Option<BTreeSet<String>>> {
        if !self.any {
            return Ok(None);
        }
        let before_types = system_node(before, "jcr:nodeTypes")?;
        let after_types = system_node(after, "jcr:nodeTypes")?;
        let read = |types: &Option<NodeState<'_>>, name: &str| -> EditResult<Option<MemoryNode>> {
            Ok(match types {
                Some(types) => types
                    .child_node(name)?
                    .map(|node| MemoryNode::read(&node))
                    .transpose()?,
                None => None,
            })
        };
        let mut modified: BTreeSet<String> = self.changed.union(&self.removed).cloned().collect();
        for name in self.changed.iter().chain(&self.removed) {
            if let Some(node) = read(&before_types, name)? {
                modified.extend(node.names("rep:primarySubtypes"));
                modified.extend(node.names("rep:mixinSubtypes"));
            }
        }
        for name in &modified {
            let Some(old) = read(&before_types, name)? else {
                continue;
            };
            let major = match read(&after_types, name)? {
                None => true,
                Some(new) => type_diff::is_major(&old, &new),
            };
            if major {
                return Ok(Some(modified));
            }
        }
        Ok(None)
    }
}

/// `TypeRegistration.apply` over the after content root `root` of the
/// super-root `head`: the overlay carrying the compiled registry, and the
/// order the registry `apply` leaves in memory iterates its child-node
/// definition lists in.
pub(crate) fn compile_types(
    provider: &dyn SegmentProvider,
    head: RecordIdentifier,
    root: RecordIdentifier,
) -> EditResult<(EditTree<'_>, DefinitionOrders)> {
    let root_state = NodeState::new(provider, root);
    let mut tree = EditTree::over_root(provider, head, root)?;
    let Some(stored) = system_node(&root_state, "jcr:nodeTypes")? else {
        return Ok((tree, DefinitionOrders::new()));
    };
    let mut types = BTreeMap::new();
    let mut stored_order = Vec::new();
    let mut definition_orders = BTreeMap::new();
    for (name, node) in stored.child_node_entries()? {
        let order: Vec<String> = node
            .child_node_entries()?
            .into_iter()
            .map(|(child, _)| child)
            .collect();
        definition_orders.insert(name.clone(), order);
        types.insert(name.clone(), MemoryNode::read(&node)?);
        stored_order.push(name);
    }
    let original = types.clone();
    let mut insertions = DefinitionOrders::new();
    Compilation {
        types: &mut types,
        stored_order: &stored_order,
        definition_orders: &definition_orders,
        insertions: &mut insertions,
    }
    .apply()?;
    let orders = insertions
        .into_iter()
        .map(|(name, lists)| {
            let lists = lists
                .into_iter()
                .map(|(list, sequence)| (list, java_order(&sequence)))
                .collect();
            (name, lists)
        })
        .collect();
    for (name, node) in &types {
        if original.get(name) == Some(node) {
            continue;
        }
        let target = tree
            .node_at_segments(&["jcr:system", "jcr:nodeTypes", name], false)?
            .ok_or_else(|| {
                EditError::rule("TypeRegistration", "/jcr:system/jcr:nodeTypes", "lost type")
            })?;
        lay_over(provider, target, node)?;
    }
    Ok((tree, orders))
}

/// The repository scan of §3.4 over the after content root `after`,
/// against the registry `TypeRegistration` left in memory: the compiled
/// registry under the content root `registry_root`, its definition lists
/// iterating in `orders`. The default types it writes join `defaults`
/// where they hold none for the path yet.
pub(crate) fn scan_repository(
    after: NodeState<'_>,
    registry_root: RecordIdentifier,
    orders: DefinitionOrders,
    modified: &BTreeSet<String>,
    defaults: &mut BTreeMap<String, String>,
) -> EditResult<()> {
    let registry_root = NodeState::new(after.provider(), registry_root);
    let registry = NodeTypeRegistry::in_memory(&registry_root, orders)?;
    for (path, default) in scan::scan(after, &registry, modified)? {
        defaults.entry(path).or_insert(default);
    }
    Ok(())
}

/// `NamespaceEditor` over the commit: whether `rep:nsdata` is rebuilt.
pub(crate) fn namespace_editor(before: &NodeState<'_>, after: &NodeState<'_>) -> EditResult<bool> {
    let old = system_node(before, "rep:namespaces")?;
    let new = system_node(after, "rep:namespaces")?;
    if old.map(|node| node.record_identifier()) == new.map(|node| node.record_identifier()) {
        return Ok(false);
    }
    namespaces::namespace_editor(old.as_ref(), new.as_ref())
}

/// `Namespaces.buildIndexNode`: the overlay replacing `rep:nsdata`.
pub(crate) fn rebuild_namespace_data(
    provider: &dyn SegmentProvider,
    head: RecordIdentifier,
    root: RecordIdentifier,
) -> EditResult<EditTree<'_>> {
    let mut tree = EditTree::over_root(provider, head, root)?;
    let Some(stored) = system_node(&NodeState::new(provider, root), "rep:namespaces")? else {
        return Ok(tree);
    };
    let data = namespaces::namespace_data(&stored)?;
    let target = tree
        .node_at_segments(&["jcr:system", "rep:namespaces", "rep:nsdata"], true)?
        .ok_or_else(|| {
            EditError::rule(
                "NamespaceEditor",
                namespaces::NAMESPACES_PATH,
                "lost rep:nsdata",
            )
        })?;
    lay_over(provider, target, &data)?;
    Ok(tree)
}

fn privilege_failure(rule: &'static str, details: &str) -> EditError {
    EditError::rule(rule, privileges::PRIVILEGES_PATH, details.to_owned())
}

/// `PrivilegeValidator` over the commit: the privileges it added, in the
/// store's child order.
pub(crate) fn validate_privileges(
    before: &NodeState<'_>,
    after: &NodeState<'_>,
) -> EditResult<Vec<String>> {
    let old = system_node(before, "rep:privileges")?;
    let new = system_node(after, "rep:privileges")?;
    if old.map(|node| node.record_identifier()) == new.map(|node| node.record_identifier()) {
        return Ok(Vec::new());
    }
    let Some(new) = new else {
        return Err(privilege_failure(
            "PRIV-42",
            "CONSTRAINT 42: Attempt to unregister a privilege definition.",
        ));
    };
    let new_order: Vec<String> = new
        .child_node_entries()?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let new = MemoryNode::read(&new)?;
    let Some(old) = old else {
        return Err(privilege_failure(
            "PRIV-44",
            "CONSTRAINT 44: Privilege store not initialized.",
        ));
    };
    let old = MemoryNode::read(&old)?;
    for (name, property) in &old.properties {
        match new.properties.get(name) {
            None => {
                return Err(privilege_failure(
                    "PRIV-46",
                    "CONSTRAINT 46: Attempt to remove a property of the privilege store.",
                ));
            }
            Some(changed) if changed != property && name != "rep:next" => {
                return Err(privilege_failure(
                    "PRIV-45",
                    "CONSTRAINT 45: Attempt to modify a property of the privilege store.",
                ));
            }
            Some(_) => {}
        }
    }
    for (name, child) in &old.children {
        match new.children.get(name) {
            None => {
                return Err(privilege_failure(
                    "PRIV-42",
                    "CONSTRAINT 42: Attempt to unregister a privilege definition.",
                ));
            }
            Some(changed) if changed != child => {
                return Err(privilege_failure(
                    "PRIV-41",
                    "CONSTRAINT 41: Attempt to modify an existing privilege definition.",
                ));
            }
            Some(_) => {}
        }
    }
    let added: Vec<String> = new_order
        .into_iter()
        .filter(|name| !old.children.contains_key(name))
        .collect();
    for name in &added {
        privileges::validate(before.provider(), &old, &new, name)?;
    }
    if old.property("rep:next") != new.property("rep:next") {
        let expected = privileges::PrivilegeBits::of(before.provider(), &old, "rep:next")?.next();
        if privileges::PrivilegeBits::of(after.provider(), &new, "rep:next")? != expected {
            return Err(privilege_failure(
                "PRIV-43",
                "CONSTRAINT 43: Next bits not updated",
            ));
        }
    }
    Ok(added)
}

/// `JcrAllCommitHook` for the privileges `added`: the overlay updating
/// `jcr:all`.
pub(crate) fn update_jcr_all<'provider>(
    provider: &'provider dyn SegmentProvider,
    head: RecordIdentifier,
    root: RecordIdentifier,
    added: &[String],
) -> EditResult<EditTree<'provider>> {
    let mut tree = EditTree::over_root(provider, head, root)?;
    let Some(stored) = system_node(&NodeState::new(provider, root), "rep:privileges")? else {
        return Ok(tree);
    };
    let mut store = MemoryNode::read(&stored)?;
    for name in added {
        privileges::update_jcr_all(provider, &mut store, name)?;
    }
    let target = tree
        .node_at_segments(&["jcr:system", "rep:privileges"], false)?
        .ok_or_else(|| privilege_failure("JcrAllCommitHook", "lost the privilege store"))?;
    lay_over(provider, target, &store)?;
    Ok(tree)
}
