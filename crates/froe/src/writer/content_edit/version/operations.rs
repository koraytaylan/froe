//! The explicit version operations (`write-versioning.md` §5.7) as the
//! commits Oak's `VersionManager` and `VersionHistory` calls make: the
//! session-side checks against the state before the call, then either a
//! write on the versionable that `VersionEditor` turns into the effect
//! (check-in, check-out, restore), or the history write the call commits
//! (labels, version removal), with what `VersionLabelsEditor` and
//! `VersionStorageEditor` do with it.
//!
//! Each is a save boundary of the batch (`write-session-semantics.md` §0):
//! the session has no pending changes when it runs, so `checkin`'s and
//! `restore`'s `InvalidItemStateException` never arises, and the calls
//! that commit on a fresh root (`checkout`, the label calls,
//! `removeVersion`) leave the session nothing to rebase.

use std::collections::BTreeSet;

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyValue;
use crate::writer::content_edit::model::{
    ContentPath, Operation, TypedProperty, TypedValue, VersionAction,
};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::definitions::effective_types;
use crate::writer::content_edit::snapshot::{node_at, typed_property};

use super::storage::{VersionWrites, history_path};
use super::view::{boolean_value, identifier_of_state, is_versionable_state, path_of_identifier};
use super::{
    BASE_VERSION, FROZEN_NODE, IS_CHECKED_OUT, RESTORE_PREFIX, ROOT_VERSION, VERSION_LABELS,
    VersionEventKind, child_path, internal_failure, null_pointer, reference, single_text,
};

/// The lock tokens the batch's session holds after `operations` (the
/// batch's operations before a call): `LockManager.lock` adds the locked
/// path to the session's open-scoped locks, `unlock` takes it away again
/// (`oak-jcr` `LockManagerImpl`).
pub(crate) fn held_locks(operations: &[Operation]) -> BTreeSet<String> {
    let mut held = BTreeSet::new();
    for operation in operations {
        match operation {
            Operation::Lock { path, .. } => {
                held.insert(path.as_str().to_owned());
            }
            Operation::Unlock { path } => {
                held.remove(path.as_str());
            }
            _ => {}
        }
    }
    held
}

/// A `BOOLEAN` `jcr:lockIsDeep`'s value (`NodeDelegate.holdsLock` reads
/// no other type).
fn lock_is_deep(node: &NodeState<'_>) -> EditResult<Option<bool>> {
    Ok(match node.property("jcr:lockIsDeep")? {
        Some(property) => match property.values {
            PropertyValues::Single(PropertyValue::Boolean(deep)) => Some(deep),
            _ => None,
        },
        None => None,
    })
}

/// `VersionManagerImpl.checkNotLocked` for the node at `path`, which
/// `checkout` and `restore` call (`checkin`, the label calls and
/// `removeVersion` do not): `NodeDelegate.isLocked` — the first of the
/// node itself carrying a `BOOLEAN` `jcr:lockIsDeep` and its nearest
/// ancestor whose `jcr:lockIsDeep` is `true`, locked only when that node
/// is `mix:lockable` (`getLock` looks no further) — and, when locked,
/// `LockManagerImpl.canUnlock`, which holds only when the session holds a
/// token for `path` itself. `jcr:lockOwner` plays no part.
pub(crate) fn check_not_locked(
    root: NodeState<'_>,
    path: &ContentPath,
    held: &BTreeSet<String>,
) -> EditResult<()> {
    let Some(node) = node_at(root, path)? else {
        return Ok(());
    };
    let mut holder = None;
    if lock_is_deep(&node)?.is_some() {
        holder = Some(node);
    } else {
        let mut ancestor = path.parent();
        while let Some(at) = ancestor {
            if let Some(state) = node_at(root, &at)?
                && lock_is_deep(&state)? == Some(true)
            {
                holder = Some(state);
                break;
            }
            ancestor = at.parent();
        }
    }
    let Some(holder) = holder else {
        return Ok(());
    };
    let registry = NodeTypeRegistry::new(&root)?;
    let template = holder.template()?;
    let lockable = effective_types(
        &registry,
        template.primary_type.as_deref(),
        &template.mixin_types,
    )?
    .iter()
    .any(|node_type| node_type.is_node_type("mix:lockable"));
    if lockable && !held.contains(path.as_str()) {
        return Err(jcr(
            "LockException",
            path,
            format!("Node at {path} is locked"),
        ));
    }
    Ok(())
}

/// One commit an explicit operation makes.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    /// The session sets `property` of the versionable at `path`, and
    /// `VersionEditor` does the rest.
    Versionable {
        path: ContentPath,
        property: &'static str,
        value: TypedProperty,
    },
    /// `<history>/jcr:versionLabels/<label>` set to the version
    /// `identifier`, or removed.
    Label {
        versionable: ContentPath,
        history: ContentPath,
        label: String,
        identifier: Option<String>,
    },
    /// The version `name` of `history` removed.
    RemoveVersion {
        versionable: ContentPath,
        history: ContentPath,
        name: String,
    },
}

/// The calls an action makes: `checkpoint` is a check-in then a
/// check-out (§3.6), every other one call.
pub(crate) fn calls(action: &VersionAction) -> Vec<VersionAction> {
    match action {
        VersionAction::Checkpoint => vec![VersionAction::Checkin, VersionAction::Checkout],
        other => vec![other.clone()],
    }
}

/// A `VersionException`, `UnsupportedRepositoryOperationException` or
/// other JCR exception the session raises before committing.
fn jcr(exception: &'static str, path: &ContentPath, details: impl Into<String>) -> EditError {
    EditError::rule(exception, path.as_str(), details)
}

/// The commit `call` (one of [`calls`]) makes on the versionable at
/// `path`, judged against the content root `root`; `None` when the call
/// commits nothing.
pub(crate) fn step(
    root: NodeState<'_>,
    path: &ContentPath,
    call: &VersionAction,
    held: &BTreeSet<String>,
) -> EditResult<Option<Step>> {
    let node = node_at(root, path)?.ok_or_else(|| {
        EditError::refused(EditProblem::NodeNotFound {
            path: path.as_str().to_owned(),
        })
    })?;
    // `checkout` checks the lock before the fresh root's versionable
    // check; `restore` once it has found the version (`restore_step`).
    if matches!(call, VersionAction::Checkout) {
        check_not_locked(root, path, held)?;
    }
    let registry = NodeTypeRegistry::new(&root)?;
    if !is_versionable_state(&registry, &node)? {
        return Err(jcr(
            "UnsupportedRepositoryOperationException",
            path,
            format!("Node at {path} is not versionable"),
        ));
    }
    let checked_out = node
        .property(IS_CHECKED_OUT)?
        .is_some_and(|flag| boolean_value(&typed_property(flag)));
    let flag = |value: bool| {
        Some(Step::Versionable {
            path: path.clone(),
            property: IS_CHECKED_OUT,
            value: super::boolean(value),
        })
    };
    match call {
        VersionAction::Checkin => Ok(if checked_out { flag(false) } else { None }),
        VersionAction::Checkout => Ok(if checked_out { None } else { flag(true) }),
        VersionAction::Checkpoint => Err(internal_failure(
            path,
            "a checkpoint reached the commit step whole; calls() splits it",
        )),
        VersionAction::Restore { version } => {
            restore_step(root, &node, path, version, held).map(Some)
        }
        VersionAction::AddLabel {
            version,
            label,
            move_label,
        } => label_step(root, &node, path, Some((version, *move_label)), label).map(Some),
        VersionAction::RemoveLabel { label } => {
            label_step(root, &node, path, None, label).map(Some)
        }
        VersionAction::RemoveVersion { version } => {
            let history = history_of(root, &node, path)?;
            if node_at(root, &child_path(&history, version))?.is_none() {
                return Err(jcr(
                    "VersionException",
                    path,
                    format!("Version {version} does not exist in this history"),
                ));
            }
            Ok(Some(Step::RemoveVersion {
                versionable: path.clone(),
                history,
                name: version.clone(),
            }))
        }
    }
}

/// The history of the versionable `node` at `path`, which must exist:
/// `ReadOnlyVersionManager.getVersionHistory` reads the node's `jcr:uuid`
/// (`getProperty(JCR_UUID).getValue(STRING)`) and places it as
/// `getVersionHistoryPath` does.
fn history_of(
    root: NodeState<'_>,
    node: &NodeState<'_>,
    path: &ContentPath,
) -> EditResult<ContentPath> {
    let identifier = identifier_of_state(node)?.ok_or_else(|| {
        null_pointer(
            path,
            "a versionable node without jcr:uuid: getProperty(JCR_UUID).getValue(STRING)",
        )
    })?;
    let history = history_path(&identifier, path)?;
    if node_at(root, &history)?.is_none() {
        return Err(jcr(
            "VersionException",
            path,
            "No version history for this node",
        ));
    }
    Ok(history)
}

/// The identifier the session gives the version `name` of `history`
/// (`IdentifierManager.getIdentifier`): its `jcr:uuid`, or — for a version
/// without one — the nearest identified ancestor's identifier and the path
/// below it, `/` and the path when none has one.
fn version_identifier(
    root: NodeState<'_>,
    history: &ContentPath,
    name: &str,
    path: &ContentPath,
) -> EditResult<String> {
    let version_path = child_path(history, name);
    let version = node_at(root, &version_path)?
        .filter(|version| {
            name != VERSION_LABELS
                && version
                    .template()
                    .is_ok_and(|template| template.primary_type.as_deref() == Some("nt:version"))
        })
        .ok_or_else(|| jcr("VersionException", path, format!("No such Version: {name}")))?;
    if let Some(identifier) = identifier_of_state(&version)? {
        return Ok(identifier);
    }
    let mut below = vec![name.to_owned()];
    let mut ancestor = Some(history.clone());
    while let Some(current) = ancestor {
        if let Some(node) = node_at(root, &current)?
            && let Some(identifier) = identifier_of_state(&node)?
        {
            below.reverse();
            return Ok(format!("{identifier}/{}", below.join("/")));
        }
        if let Some(segment) = current.name() {
            below.push(segment.to_owned());
        }
        ancestor = current.parent();
    }
    below.reverse();
    Ok(format!("/{}", below.join("/")))
}

/// `restore(path, version, false)`'s session side (§3.9).
fn restore_step(
    root: NodeState<'_>,
    node: &NodeState<'_>,
    path: &ContentPath,
    version: &str,
    held: &BTreeSet<String>,
) -> EditResult<Step> {
    let history = history_of(root, node, path)?;
    if version == ROOT_VERSION {
        return Err(jcr(
            "VersionException",
            path,
            "Restore of root version not possible",
        ));
    }
    let identifier = version_identifier(root, &history, version, path)?;
    // `checkNotLocked(n)`, `n` being the history's versionable — the node
    // at `path`, whose identifier placed the history.
    check_not_locked(root, path, held)?;
    let version_path = child_path(&history, version);
    // `VersionDelegate.getFrozenNode`, which `getExisting` calls first.
    let frozen = node_at(root, &child_path(&version_path, FROZEN_NODE))?.ok_or_else(|| {
        jcr(
            "RepositoryException",
            path,
            format!(
                "Inconsistent version storage. Version at {version_path} does not have a \
                 jcr:frozenNode"
            ),
        )
    })?;
    check_existing(root, frozen, path)?;
    Ok(Step::Versionable {
        path: path.clone(),
        property: BASE_VERSION,
        value: reference(&format!("{RESTORE_PREFIX}{identifier}")),
    })
}

/// `getExisting`: a node of the frozen tree, or the versionable of a
/// versioned child's history, that exists outside the restored node
/// fails the restore with `ItemExistsException`.
fn check_existing(
    root: NodeState<'_>,
    frozen: NodeState<'_>,
    path: &ContentPath,
) -> EditResult<()> {
    let mut pending = vec![frozen];
    let prefix = path.as_str();
    while let Some(node) = pending.pop() {
        let primary = node.template()?.primary_type.clone();
        let identifier = if primary.as_deref() == Some("nt:versionedChild") {
            match node
                .property("jcr:childVersionHistory")?
                .and_then(|history| single_text(&typed_property(history)))
            {
                Some(history) => match path_of_identifier(root, &history)? {
                    Some(history_path) => node_at(root, &history_path)?
                        .map(|history| history.property("jcr:versionableUuid"))
                        .transpose()?
                        .flatten()
                        .and_then(|uuid| single_text(&typed_property(uuid))),
                    None => None,
                },
                None => None,
            }
        } else {
            node.property("jcr:frozenUuid")?
                .and_then(|uuid| single_text(&typed_property(uuid)))
                .filter(|uuid| !uuid.is_empty() && !uuid.contains('/'))
        };
        if let Some(identifier) = identifier
            && let Some(existing) = path_of_identifier(root, &identifier)?
            && !existing.as_str().starts_with(prefix)
        {
            return Err(jcr(
                "ItemExistsException",
                path,
                format!(
                    "Unable to restore with removeExisting=false. Existing nodes in workspace: [{existing}]"
                ),
            ));
        }
        for (name, child) in node.child_node_entries()? {
            if !name.starts_with(':') {
                pending.push(child);
            }
        }
    }
    Ok(())
}

/// `addVersionLabel` (`set` = the version name and `moveLabel`) or
/// `removeVersionLabel` (§3.7), session side and `VersionLabelsEditor`.
fn label_step(
    root: NodeState<'_>,
    node: &NodeState<'_>,
    path: &ContentPath,
    set: Option<(&String, bool)>,
    label: &str,
) -> EditResult<Step> {
    let history = history_of(root, node, path)?;
    let label = &oak_label(root, path, label)?;
    let labels = node_at(root, &child_path(&history, VERSION_LABELS))?;
    // `Tree.getProperty` and `hasProperty` see no hidden property.
    let existing = match &labels {
        Some(labels) if !label.starts_with(':') => labels.property(label)?,
        _ => None,
    };
    let identifier = if let Some((version, move_label)) = set {
        if node_at(root, &child_path(&history, version))?.is_none() {
            return Err(jcr(
                "VersionException",
                path,
                format!("No such Version: {version}"),
            ));
        }
        if existing.is_some() && !move_label {
            return Err(jcr(
                "LabelExistsVersionException",
                path,
                format!("Version label {label} already exists on this version history"),
            ));
        }
        if label.starts_with(':') {
            // `AbstractMutableTree.setProperty`'s
            // `checkArgument(!isHidden(name))`.
            return Err(jcr(
                "IllegalArgumentException",
                path,
                format!("the version label {label} is a hidden name"),
            ));
        }
        if version == ROOT_VERSION {
            return Err(EditError::rule(
                "OakVersion0002",
                path.as_str(),
                format!("Not a valid version on this history: {version}"),
            ));
        }
        Some(version_identifier(root, &history, version, path)?)
    } else {
        if existing.is_none() {
            return Err(jcr(
                "VersionException",
                path,
                format!("Version label {label} does not exist on this version history"),
            ));
        }
        None
    };
    Ok(Step::Label {
        versionable: path.clone(),
        history,
        label: label.to_owned(),
        identifier,
    })
}

/// `sessionContext.getOakName(label)`, the first thing `addVersionLabel`
/// and `removeVersionLabel` do (`oak-jcr` `VersionHistoryImpl`): an
/// expanded name is mapped, anything else is its own Oak name, and only an
/// expanded name with an unregistered URI fails. The rest of the label's
/// checks are Oak's own: a hidden name is refused by the tree, and
/// `NameValidator` judges the label commit's new property name.
fn oak_label(root: NodeState<'_>, path: &ContentPath, label: &str) -> EditResult<String> {
    crate::writer::content_edit::system::session_oak_name(&root, label)?.ok_or_else(|| {
        jcr(
            "RepositoryException",
            path,
            format!("Invalid jcr name {label}"),
        )
    })
}

impl VersionWrites<'_, '_> {
    /// Writes a [`Step::Label`] or [`Step::RemoveVersion`] — the call's
    /// commit and, for a removal, `VersionStorageEditor`'s relinking.
    pub(crate) fn history_step(&mut self, step: &Step) -> EditResult<()> {
        match step {
            Step::Versionable { path, .. } => Err(internal_failure(
                path,
                "a versionable write is the session's, not the history's",
            )),
            Step::Label {
                versionable,
                history,
                label,
                identifier,
            } => {
                let labels = child_path(history, VERSION_LABELS);
                let value = identifier.as_ref().map(|identifier| {
                    TypedProperty::single(TypedValue::Reference(identifier.clone()))
                });
                let kind = if value.is_some() {
                    VersionEventKind::LabelAdded
                } else {
                    VersionEventKind::LabelRemoved
                };
                self.set(&labels, label, value)?;
                self.event(kind, versionable, Some(label.clone()));
                Ok(())
            }
            Step::RemoveVersion {
                versionable,
                history,
                name,
            } => {
                if name == ROOT_VERSION {
                    return Err(EditError::rule(
                        "OakVersion0007",
                        history.as_str(),
                        "Removal of root version not allowed.",
                    ));
                }
                // `jcr:versionLabels` too reaches `removeVersion`, which
                // dereferences its missing `jcr:uuid`.
                self.remove_version(versionable, history, name)
            }
        }
    }
}
