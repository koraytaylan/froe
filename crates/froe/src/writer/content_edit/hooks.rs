//! The commit hooks Oak runs on a save, judged over a written batch
//! (specification §3, §5.1–§5.3).
//!
//! Each hook is either reproduced as a check — `TypeEditor`,
//! `NameValidator`, `ConflictValidator` — or stood in for by a refusal
//! predicate of §3.12 when froe cannot evaluate what it evaluates.
//! Access-control content is the access-control code's: its validators and
//! `PermissionHook` run in the pipeline (`write-access-control.md`); so do
//! the user, cache, token and external-identity validators
//! (`write-user-management.md` §5). A refusal names its rule and the path;
//! every predicate may refuse more than Oak would reject, never less
//! (invariant 1).
//!
//! The checks run over the written records, before anything is published:
//! every node an operation touches, every node of an added, removed,
//! moved or copied subtree (invariant 2), and every ancestor the diff
//! passes through on the way.

mod name_validator;
mod type_editor;

#[cfg(test)]
mod tests;

use crate::writer::content_edit::tree::DataStore;
use std::collections::{BTreeMap, BTreeSet};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::changes::{NodeChange, for_each_node_change};
use crate::writer::content_edit::model::{ContentPath, Operation};
use crate::writer::content_edit::node_types::{DefinitionOrders, NodeTypeRegistry};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::{ChangeScope, ContentChange};

use name_validator::NameValidator;
pub(crate) use type_editor::{EffectiveType, TypeEditor, is_valid_uuid};

/// The refusals an operation earns by what it names, before it is applied.
pub(crate) fn check_operation(operation: &Operation) -> EditResult<()> {
    crate::writer::content_edit::system::check_operation_paths(operation)
}

/// Who wrote the changes the hooks judge.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    /// The session: every check applies.
    Session,
    /// `VersionHook`, earlier in the same commit: only the editors that
    /// follow it in the chain.
    VersionHook,
}

/// The state the hooks run against.
pub(crate) struct Hooks<'provider> {
    provider: &'provider dyn SegmentProvider,
    registry: NodeTypeRegistry<'provider>,
    after_root: NodeState<'provider>,
    names: NameValidator,
    registration: bool,
    /// The data store an external binary's length is read from.
    data_store: Option<DataStore>,
}

impl<'provider> Hooks<'provider> {
    /// Hooks over the commit that wrote `after_root`. The registry is read
    /// from `registry_root` — the after state with the registry compiled
    /// (`write-registration-and-blobs.md` §3.3), the after state itself when
    /// no type changed — and the namespaces from the after state, as Oak's
    /// hooks read them. A `registration` commit is a registry call's own
    /// write, which the session's protection rules do not judge (§1.4).
    pub(crate) fn new(
        provider: &'provider dyn SegmentProvider,
        registry_root: RecordIdentifier,
        after_root: RecordIdentifier,
        registration: bool,
    ) -> Result<Self> {
        let after_root = NodeState::new(provider, after_root);
        Ok(Self {
            provider,
            registry: NodeTypeRegistry::new(&NodeState::new(provider, registry_root))?,
            names: NameValidator::new(&after_root)?,
            after_root,
            registration,
            data_store: None,
        })
    }

    /// These hooks reading the registry `TypeRegistration.apply` left in
    /// memory, whose definition lists iterate in `orders`, when the commit
    /// changed the types: `TypeEditorProvider` hands that registry to the
    /// `TypeEditor` of every such commit, scanning or not
    /// (`write-registration-and-blobs.md` §3.4).
    pub(crate) fn with_definition_orders(mut self, orders: Option<&DefinitionOrders>) -> Self {
        if let Some(orders) = orders {
            self.registry = self.registry.with_orders(orders.clone());
        }
        self
    }

    /// These hooks reading the length of an existing external binary from
    /// `data_store`.
    pub(crate) fn with_data_store(mut self, data_store: Option<&DataStore>) -> Self {
        self.data_store = data_store.cloned();
        self
    }

    /// Runs every check over `changes`, and returns the default primary
    /// types `TypeEditor` writes for the reported nodes without one, by path
    /// (`write-session-semantics.md` §8.2).
    pub(crate) fn check(&self, changes: &[ContentChange]) -> EditResult<BTreeMap<String, String>> {
        self.check_written(changes, Writer::Session)
    }

    /// Runs the whiteboard editors over what `VersionHook` wrote in the
    /// commit — `TypeEditor` and `NameValidator`, which run after it in the
    /// chain and so see its writes (specification §1.6): version histories
    /// and versions, check-in and check-out state, restored content.
    /// The session's own rules (§3.12) judge only the session's changes.
    pub(crate) fn check_hook_writes(
        &self,
        changes: &[ContentChange],
    ) -> EditResult<BTreeMap<String, String>> {
        self.check_written(changes, Writer::VersionHook)
    }

    fn check_written(
        &self,
        changes: &[ContentChange],
        writer: Writer,
    ) -> EditResult<BTreeMap<String, String>> {
        let mut ancestors = BTreeSet::new();
        for change in changes {
            let mut parent = change.path.parent();
            while let Some(path) = parent {
                parent = path.parent();
                ancestors.insert(path.as_str().to_owned());
            }
            if change.scope == ChangeScope::Subtree
                && change.before.is_some()
                && change.after.is_none()
            {
                self.check_removed_child(&change.path)?;
            }
        }
        let defaults = self.default_primary_types(changes, &ancestors)?;
        let type_editor =
            TypeEditor::new(&self.registry, &defaults).with_data_store(self.data_store.as_ref());
        for_each_node_change(self.provider, changes, |change: NodeChange<'_>| {
            if writer == Writer::Session {
                self.check_node(&change)?;
            }
            if !change.is_hidden() {
                let parent = match change.walked_parent {
                    Some(parent) => Some(parent),
                    None => self.after_parent(&change.path)?,
                };
                type_editor.check(&change, parent.as_ref())?;
            }
            self.names.check(&change)
        })?;
        for ancestor in ancestors {
            let path = ContentPath::parse(&ancestor).unwrap_or_else(|_| ContentPath::root());
            if defaults.contains_key(path.as_str())
                && let Some(node) = self.after_node(&path)?
            {
                // A defaulted ancestor's primary type changed: `TypeEditor`
                // validates it fully, as against a before state without one.
                type_editor.check(
                    &NodeChange {
                        path: path.clone(),
                        before: Some(node),
                        after: Some(node),
                        walked_parent: None,
                    },
                    self.after_parent(&path)?.as_ref(),
                )?;
            }
            self.check_ancestor(&path, &defaults)?;
        }
        Ok(defaults)
    }

    /// `TypeEditor.childNodeChanged`'s default (§8.2): every reported node
    /// — an ancestor of a change, or a visible node of a change — without a
    /// `NAME` `jcr:primaryType` gets its parent's default child type,
    /// parents first; none available fails the commit with constraint 4.
    fn default_primary_types(
        &self,
        changes: &[ContentChange],
        ancestors: &BTreeSet<String>,
    ) -> EditResult<BTreeMap<String, String>> {
        let mut reported = ancestors.clone();
        for_each_node_change(
            self.provider,
            changes,
            |change: NodeChange<'_>| -> EditResult<()> {
                if change.after.is_some() && !change.is_hidden() {
                    reported.insert(change.path.as_str().to_owned());
                }
                Ok(())
            },
        )?;
        let mut defaults: BTreeMap<String, String> = BTreeMap::new();
        for path in reported {
            let path = ContentPath::parse(&path).unwrap_or_else(|_| ContentPath::root());
            let Some(node) = self.after_node(&path)? else {
                continue;
            };
            if node.template()?.primary_type.is_some() {
                continue;
            }
            let no_default = || {
                EditError::rule(
                    "TypeEditor",
                    path.as_str(),
                    "constraint 4: no default primary type available",
                )
            };
            let (Some(parent_path), Some(name)) = (path.parent(), path.name()) else {
                return Err(no_default());
            };
            let Some(parent) = self.after_node(&parent_path)? else {
                return Err(no_default());
            };
            let effective = self.effective(&parent, &parent_path, &defaults)?;
            let default = effective.default_type(name)?.ok_or_else(no_default)?;
            defaults.insert(path.as_str().to_owned(), default);
        }
        Ok(defaults)
    }

    fn after_node(&self, path: &ContentPath) -> Result<Option<NodeState<'provider>>> {
        crate::writer::content_edit::snapshot::node_at(self.after_root, path)
    }

    fn after_parent(&self, path: &ContentPath) -> Result<Option<NodeState<'provider>>> {
        match path.parent() {
            Some(parent) => self.after_node(&parent),
            None => Ok(None),
        }
    }

    fn effective(
        &self,
        node: &NodeState<'_>,
        path: &ContentPath,
        defaults: &BTreeMap<String, String>,
    ) -> EditResult<EffectiveType<'provider>> {
        let template = node.template()?;
        EffectiveType::of(
            &self.registry,
            path,
            template
                .primary_type
                .as_deref()
                .or_else(|| defaults.get(path.as_str()).map(String::as_str)),
            &template.mixin_types,
        )
    }

    /// `childNodeDeleted`: a mandatory child cannot be removed.
    fn check_removed_child(&self, path: &ContentPath) -> EditResult<()> {
        let (Some(parent_path), Some(name)) = (path.parent(), path.name()) else {
            return Ok(());
        };
        let Some(parent) = self.after_node(&parent_path)? else {
            return Ok(());
        };
        if parent.child_node(name)?.is_some() {
            return Ok(());
        }
        let effective = self.effective(&parent, &parent_path, &BTreeMap::new())?;
        if effective
            .mandatory_child_nodes()
            .iter()
            .any(|mandatory| mandatory == name)
        {
            return Err(EditError::rule(
                "TypeEditor",
                parent_path.as_str(),
                format!("constraint 26: mandatory child node {name} can not be removed"),
            ));
        }
        Ok(())
    }

    /// The §3.12 predicates for one reported node.
    fn check_node(&self, change: &NodeChange<'provider>) -> EditResult<()> {
        let path = &change.path;
        crate::writer::content_edit::system::check_changed_node(
            path,
            change.before.is_some(),
            self.registration,
        )?;
        if change.is_hidden() {
            return Ok(());
        }
        if let Some(after) = &change.after {
            let template = after.template()?;
            if template
                .mixin_types
                .iter()
                .any(|mixin| mixin == "rep:MergeConflict")
            {
                return Err(EditError::rule(
                    "R-merge-conflict",
                    path.as_str(),
                    "ConflictValidator fails a commit carrying rep:MergeConflict",
                ));
            }
        }
        Ok(())
    }

    /// The predicate the diff applies to the nodes it passes through: a
    /// valid effective type (`TypeEditor` computes one for every changed
    /// node). A checked-in versionable ancestor is `VersionEditor`'s
    /// (`write-versioning.md` §4.1).
    fn check_ancestor(
        &self,
        path: &ContentPath,
        defaults: &BTreeMap<String, String>,
    ) -> EditResult<()> {
        if let Some(node) = self.after_node(path)? {
            self.effective(&node, path, defaults)?;
        }
        Ok(())
    }
}
