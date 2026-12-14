//! The frozen node of a check-in (`write-versioning.md` §3.4,
//! `VersionableState.createFrozen`), and the frozen state `F` automatic
//! versioning compares between the batch's start and end (§5.2).
//!
//! One level of a frozen tree is computed the same way for both: the
//! source's identity, the properties the on-parent-version provider copies
//! (`OPVVersion` at the versionable, `OPVForceCopy` below a copy), and each
//! visible child's fate by its own definition's action — a frozen copy, an
//! `nt:versionedChild`, or nothing.

use std::collections::HashSet;

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Error;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{ContentPath, OnParentVersion, TypedProperty};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::{EditedChild, EditedNode, NodeView, names_property};

use super::opv::{EffectiveTypes, lookup_failure};
use super::storage::{VersionWrites, new_node, no_primary_type};
use super::view::{children_of, is_versionable_view, properties_of, property_of, types_of};
use super::{
    VERSION_HISTORY, VERSION_PROPERTY_NAMES, child_path, internal_failure, name, null_pointer,
    reference, single_text, string,
};

/// `jcr:primaryType`, `jcr:uuid`, `jcr:mixinTypes`: never copied.
const BASIC_PROPERTIES: [&str; 3] = ["jcr:primaryType", "jcr:uuid", "jcr:mixinTypes"];

/// The identity a frozen node records of its source.
const FROZEN_IDENTITY: [&str; 3] = [
    "jcr:frozenUuid",
    "jcr:frozenPrimaryType",
    "jcr:frozenMixinTypes",
];

/// The provider a level copies its properties with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyMode {
    /// `OPVVersion`: the versionable itself.
    Version,
    /// `OPVForceCopy`: below a copied child.
    Copy,
}

/// What a frozen level makes of one child.
pub(crate) enum FrozenChild<'tree, 'provider> {
    /// A frozen copy of the child, identified by its own `jcr:uuid` when
    /// it has one, else by its parent's identifier and its name.
    Copy {
        view: NodeView<'tree, 'provider>,
        own_identifier: Option<String>,
    },
    /// An `nt:versionedChild` naming the child's history.
    Versioned(String),
}

/// One level of a frozen tree.
pub(crate) struct FrozenLevel<'tree, 'provider> {
    pub(crate) primary: Option<String>,
    pub(crate) mixins: Vec<String>,
    /// The copied properties, in the source's order.
    pub(crate) properties: Vec<(String, TypedProperty)>,
    /// The children the frozen node gets, in the source's order.
    pub(crate) children: Vec<(String, FrozenChild<'tree, 'provider>)>,
    /// The failure Oak's check-in would raise building this level.
    pub(crate) failure: Option<EditError>,
}

/// `OakVersion0003` (`OPV_ABORT_ITEM_PRESENT`).
fn abort(path: &ContentPath, item: &str) -> EditError {
    EditError::rule(
        "OakVersion0003",
        path.as_str(),
        format!("Checkin aborted due to OPV abort in {item}"),
    )
}

/// One level of the frozen tree of `view` (at `path`, identified by
/// `identifier`), copied with `mode`.
pub(crate) fn level<'tree, 'provider>(
    provider: &'provider dyn SegmentProvider,
    registry: &NodeTypeRegistry<'provider>,
    view: &NodeView<'tree, 'provider>,
    path: &ContentPath,
    mode: CopyMode,
) -> EditResult<FrozenLevel<'tree, 'provider>> {
    let (primary, mixins) = types_of(provider, view)?;
    let effective = EffectiveTypes::of(registry, primary.as_deref(), &mixins)?;
    let mut level = FrozenLevel {
        primary,
        mixins,
        properties: Vec::new(),
        children: Vec::new(),
        failure: None,
    };
    for (property, value) in properties_of(provider, view)? {
        let action = match property_action(&effective, path, &property, &value, mode) {
            Ok(action) => action,
            Err(failure) => {
                level.failure.get_or_insert(failure);
                continue;
            }
        };
        if action == OnParentVersion::Abort {
            level.failure.get_or_insert(abort(path, &property));
            continue;
        }
        let hidden = property.starts_with(':') && property != ":childOrder";
        if BASIC_PROPERTIES.contains(&property.as_str()) || hidden {
            continue;
        }
        if matches!(action, OnParentVersion::Copy | OnParentVersion::Version) {
            level.properties.push((property, value));
        }
    }
    for (child_name, child) in children_of(provider, view)? {
        if child_name.starts_with(':') {
            continue;
        }
        let (child_primary, child_mixins) = types_of(provider, &child)?;
        let child_types =
            EffectiveTypes::of(registry, child_primary.as_deref(), &child_mixins)?.names();
        let Some(action) = effective.child_action(path.as_str(), &child_name, &child_types)? else {
            level.failure.get_or_insert(lookup_failure(
                path.as_str(),
                format!("no matching child node definition found for {child_name}"),
            ));
            continue;
        };
        match action {
            OnParentVersion::Abort => {
                level.failure.get_or_insert(abort(path, &child_name));
            }
            OnParentVersion::Version if is_versionable_view(registry, provider, &child)? => {
                let child_path = child_path(path, &child_name);
                let Some(history) = property_of(provider, &child, VERSION_HISTORY)?
                    .and_then(|history| single_text(&history))
                else {
                    // `versionedChild`: `src.getProperty(JCR_VERSIONHISTORY)
                    // .getValue(REFERENCE)`.
                    level.failure.get_or_insert(null_pointer(
                        &child_path,
                        "a versionable child without jcr:versionHistory: \
                         getProperty(JCR_VERSIONHISTORY).getValue(REFERENCE)",
                    ));
                    continue;
                };
                level
                    .children
                    .push((child_name, FrozenChild::Versioned(history)));
            }
            OnParentVersion::Version | OnParentVersion::Copy => {
                let own_identifier =
                    property_of(provider, &child, "jcr:uuid")?.and_then(|uuid| single_text(&uuid));
                level.children.push((
                    child_name,
                    FrozenChild::Copy {
                        view: child,
                        own_identifier,
                    },
                ));
            }
            OnParentVersion::Initialize | OnParentVersion::Compute | OnParentVersion::Ignore => {}
        }
    }
    Ok(level)
}

/// The action a provider gives a property (§3.4 step 2).
fn property_action(
    effective: &EffectiveTypes<'_>,
    path: &ContentPath,
    property: &str,
    value: &TypedProperty,
    mode: CopyMode,
) -> EditResult<OnParentVersion> {
    if mode == CopyMode::Copy {
        return Ok(OnParentVersion::Copy);
    }
    if BASIC_PROPERTIES.contains(&property) || FROZEN_IDENTITY.contains(&property) {
        return Ok(OnParentVersion::Ignore);
    }
    if property.starts_with(':') {
        return Ok(if property == ":childOrder" {
            OnParentVersion::Copy
        } else {
            OnParentVersion::Ignore
        });
    }
    effective
        .property_action(path.as_str(), property, value.is_multiple())?
        .ok_or_else(|| {
            lookup_failure(
                path.as_str(),
                format!("no matching property definition found for {property}"),
            )
        })
}

/// A child's identifier for the frozen tree (§3.4 step 3): its own
/// `jcr:uuid`, else its parent's identifier and its name.
fn child_identifier(parent: &str, child: &str, own: Option<String>) -> String {
    own.unwrap_or_else(|| format!("{parent}/{child}"))
}

impl VersionWrites<'_, '_> {
    /// `createFrozen(versionable, identifier, frozenPath, VERSION)`: the
    /// frozen node of the versionable at `source`, built from the overlay.
    pub(crate) fn freeze(
        &mut self,
        source: &ContentPath,
        identifier: &str,
        frozen_path: &ContentPath,
    ) -> EditResult<EditedNode> {
        let mut guard = FrozenBuildGuard::default();
        let mut frozen = {
            let provider = self.provider();
            let view = self
                .view(source)?
                .ok_or_else(|| internal_failure(source, "the node to check in is missing"))?;
            build(
                provider,
                &self.registry,
                &view,
                source,
                identifier,
                frozen_path,
                CopyMode::Version,
                &mut guard,
            )?
        };
        if self.frozen_referenceable {
            for path in guard.identities {
                let fresh = self.identifier(&path, "jcr:uuid")?;
                if let Some(node) = descend(&mut frozen, frozen_path, &path) {
                    node.properties
                        .insert("jcr:uuid".to_owned(), Some(string(&fresh)));
                }
            }
        }
        Ok(frozen)
    }
}

const MAX_FROZEN_BUILD_DEPTH: usize = 256;
const MAX_FROZEN_DIFF_DEPTH: usize = 1024;
const MAX_FROZEN_VISITS: usize = 1_000_000;

#[derive(Default)]
struct FrozenBuildGuard {
    identities: Vec<ContentPath>,
    active_records: HashSet<RecordIdentifier>,
    depth: usize,
    visits: usize,
}

/// The frozen node of one level and, recursively, its copies; the frozen
/// paths are listed in creation order for their identifiers.
#[expect(
    clippy::too_many_arguments,
    reason = "the recursion carries the source, its identity and the frozen path together"
)]
fn build<'provider>(
    provider: &'provider dyn SegmentProvider,
    registry: &NodeTypeRegistry<'provider>,
    view: &NodeView<'_, 'provider>,
    source: &ContentPath,
    identifier: &str,
    frozen_path: &ContentPath,
    mode: CopyMode,
    guard: &mut FrozenBuildGuard,
) -> EditResult<EditedNode> {
    if guard.depth >= MAX_FROZEN_BUILD_DEPTH {
        return Err(EditError::Store(Error::InvalidFormat {
            details: format!(
                "frozen tree build at {source} exceeds maximum depth of {MAX_FROZEN_BUILD_DEPTH}"
            ),
        }));
    }
    guard.visits += 1;
    if guard.visits > MAX_FROZEN_VISITS {
        return Err(EditError::Store(Error::InvalidFormat {
            details: format!("frozen tree build exceeds {MAX_FROZEN_VISITS} nodes"),
        }));
    }
    let stored = match view {
        NodeView::Stored(node) => {
            let record = node.record_identifier();
            if !guard.active_records.insert(record) {
                return Err(EditError::Store(Error::InvalidFormat {
                    details: format!(
                        "node record {record} is contained in its own subtree; the node records \
                         form a cycle"
                    ),
                }));
            }
            Some(record)
        }
        NodeView::Edited(_) => None,
    };
    guard.depth += 1;
    let result = build_level(
        provider,
        registry,
        view,
        source,
        identifier,
        frozen_path,
        mode,
        guard,
    );
    guard.depth -= 1;
    if let Some(record) = stored {
        guard.active_records.remove(&record);
    }
    result
}

#[expect(
    clippy::too_many_arguments,
    reason = "the recursion carries the source, its identity and the frozen path together"
)]
fn build_level<'provider>(
    provider: &'provider dyn SegmentProvider,
    registry: &NodeTypeRegistry<'provider>,
    view: &NodeView<'_, 'provider>,
    source: &ContentPath,
    identifier: &str,
    frozen_path: &ContentPath,
    mode: CopyMode,
    guard: &mut FrozenBuildGuard,
) -> EditResult<EditedNode> {
    let level = level(provider, registry, view, source, mode)?;
    // `initFrozen`'s `primaryTypeOf(node)` precedes `copyProperties` and
    // the children.
    let Some(primary) = level.primary else {
        return Err(no_primary_type(source));
    };
    if let Some(failure) = level.failure {
        return Err(failure);
    }
    guard.identities.push(frozen_path.clone());
    let mut frozen = new_node("nt:frozenNode");
    frozen
        .properties
        .insert("jcr:frozenUuid".to_owned(), Some(string(identifier)));
    frozen
        .properties
        .insert("jcr:frozenPrimaryType".to_owned(), Some(name(&primary)));
    if !level.mixins.is_empty() {
        frozen.properties.insert(
            "jcr:frozenMixinTypes".to_owned(),
            Some(names_property(level.mixins)),
        );
    }
    for (property, value) in level.properties {
        frozen.properties.insert(property, Some(value));
    }
    for (child_name, child) in level.children {
        let child_frozen_path = child_path(frozen_path, &child_name);
        let node = match child {
            FrozenChild::Versioned(history) => {
                let mut versioned = new_node("nt:versionedChild");
                versioned.properties.insert(
                    "jcr:childVersionHistory".to_owned(),
                    Some(reference(&history)),
                );
                versioned
            }
            FrozenChild::Copy {
                view: child_view,
                own_identifier,
            } => build(
                provider,
                registry,
                &child_view,
                &child_path(source, &child_name),
                &child_identifier(identifier, &child_name, own_identifier),
                &child_frozen_path,
                CopyMode::Copy,
                guard,
            )?,
        };
        frozen
            .children
            .insert(child_name, EditedChild::Present(Box::new(node)));
    }
    Ok(frozen)
}

/// The node at `path` inside the frozen tree rooted at `root_path`.
fn descend<'node>(
    root: &'node mut EditedNode,
    root_path: &ContentPath,
    path: &ContentPath,
) -> Option<&'node mut EditedNode> {
    let skip = root_path.segments().count();
    let mut node = root;
    for segment in path.segments().skip(skip) {
        node = match node.children.get_mut(segment) {
            Some(EditedChild::Present(child)) => child,
            _ => return None,
        };
    }
    Some(node)
}

enum DiffStep<'provider> {
    Complete {
        before: RecordIdentifier,
        after: RecordIdentifier,
    },
    Visit {
        before: NodeState<'provider>,
        after: NodeState<'provider>,
        before_path: ContentPath,
        after_path: ContentPath,
        mode: CopyMode,
        identifier: String,
        depth: usize,
    },
}

/// §5.2: whether the frozen state of the versionable `before` (in the
/// batch's start state) differs from that of `after` (in its end state),
/// both identified by `identifier`. Identifiers of frozen nodes and
/// version properties are not part of it; a level Oak's check-in would
/// fail on compares by its first failure, then by the items it could
/// read. Subtrees whose records are equal and that are reached the same
/// way are not entered.
pub(crate) fn frozen_states_differ<'provider>(
    provider: &'provider dyn SegmentProvider,
    registry: &NodeTypeRegistry<'provider>,
    before: NodeState<'provider>,
    after: NodeState<'provider>,
    before_path: &ContentPath,
    after_path: &ContentPath,
    identifier: &str,
) -> EditResult<bool> {
    let mut active_before = HashSet::new();
    let mut active_after = HashSet::new();
    let mut visits = 0usize;
    let mut pending = vec![DiffStep::Visit {
        before,
        after,
        before_path: before_path.clone(),
        after_path: after_path.clone(),
        mode: CopyMode::Version,
        identifier: identifier.to_owned(),
        depth: 0,
    }];
    while let Some(step) = pending.pop() {
        let (before, after, before_path, after_path, mode, identifier, depth) = match step {
            DiffStep::Complete { before, after } => {
                active_before.remove(&before);
                active_after.remove(&after);
                continue;
            }
            DiffStep::Visit {
                before,
                after,
                before_path,
                after_path,
                mode,
                identifier,
                depth,
            } => (
                before,
                after,
                before_path,
                after_path,
                mode,
                identifier,
                depth,
            ),
        };
        let before_id = before.record_identifier();
        let after_id = after.record_identifier();
        if before_id == after_id {
            continue;
        }
        if depth >= MAX_FROZEN_DIFF_DEPTH {
            return Err(EditError::Store(Error::InvalidFormat {
                details: format!(
                    "frozen diff traversal exceeds maximum depth of {MAX_FROZEN_DIFF_DEPTH}"
                ),
            }));
        }
        visits += 1;
        if visits > MAX_FROZEN_VISITS {
            return Err(EditError::Store(Error::InvalidFormat {
                details: format!("frozen diff traversal exceeds {MAX_FROZEN_VISITS} nodes"),
            }));
        }
        if !active_before.insert(before_id) {
            return Err(EditError::Store(Error::InvalidFormat {
                details: format!(
                    "node record {before_id} is contained in its own subtree; the node records \
                     form a cycle"
                ),
            }));
        }
        if !active_after.insert(after_id) {
            return Err(EditError::Store(Error::InvalidFormat {
                details: format!(
                    "node record {after_id} is contained in its own subtree; the node records \
                     form a cycle"
                ),
            }));
        }
        pending.push(DiffStep::Complete {
            before: before_id,
            after: after_id,
        });
        let before_view = NodeView::Stored(before);
        let after_view = NodeView::Stored(after);
        let old = level(provider, registry, &before_view, &before_path, mode)?;
        let new = level(provider, registry, &after_view, &after_path, mode)?;
        if levels_differ(&old, &new, &before_path, &after_path) {
            return Ok(true);
        }
        if queue_child_diffs(
            old.children,
            new.children,
            &before_path,
            &after_path,
            &identifier,
            depth,
            &mut pending,
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn levels_differ(
    old: &FrozenLevel<'_, '_>,
    new: &FrozenLevel<'_, '_>,
    before_path: &ContentPath,
    after_path: &ContentPath,
) -> bool {
    // A level Oak's check-in fails on differs when the failure does;
    // with the same failure on both sides its other items still decide
    // (case 9: an ABORT property kept, a COPY property changed).
    if old
        .failure
        .as_ref()
        .map(|failure| failure.to_string().replace(before_path.as_str(), ""))
        != new
            .failure
            .as_ref()
            .map(|failure| failure.to_string().replace(after_path.as_str(), ""))
    {
        return true;
    }
    if old.primary != new.primary
        || old.mixins != new.mixins
        || without_version_properties(&old.properties)
            != without_version_properties(&new.properties)
    {
        return true;
    }
    let names = |level: &FrozenLevel<'_, '_>| -> Vec<String> {
        let mut names: Vec<String> = level
            .children
            .iter()
            .map(|(child, _)| child.clone())
            .collect();
        names.sort();
        names
    };
    names(old) != names(new)
}

fn queue_child_diffs<'provider>(
    old_children: Vec<(String, FrozenChild<'_, 'provider>)>,
    mut new_children: Vec<(String, FrozenChild<'_, 'provider>)>,
    before_path: &ContentPath,
    after_path: &ContentPath,
    identifier: &str,
    depth: usize,
    pending: &mut Vec<DiffStep<'provider>>,
) -> bool {
    for (child_name, old_child) in old_children {
        let position = new_children
            .iter()
            .position(|(other, _)| *other == child_name)
            .unwrap_or_else(|| unreachable!("the names are equal"));
        let (_, new_child) = new_children.swap_remove(position);
        match (old_child, new_child) {
            (FrozenChild::Versioned(old_history), FrozenChild::Versioned(new_history)) => {
                if old_history != new_history {
                    return true;
                }
            }
            (
                FrozenChild::Copy {
                    view: NodeView::Stored(old_node),
                    own_identifier: old_identifier,
                },
                FrozenChild::Copy {
                    view: NodeView::Stored(new_node),
                    own_identifier: new_identifier,
                },
            ) => {
                let old_identifier = child_identifier(identifier, &child_name, old_identifier);
                let new_identifier = child_identifier(identifier, &child_name, new_identifier);
                if old_identifier != new_identifier {
                    return true;
                }
                pending.push(DiffStep::Visit {
                    before: old_node,
                    after: new_node,
                    before_path: child_path(before_path, &child_name),
                    after_path: child_path(after_path, &child_name),
                    mode: CopyMode::Copy,
                    identifier: old_identifier,
                    depth: depth + 1,
                });
            }
            _ => return true,
        }
    }
    false
}

/// The copied properties without the version properties, which Oak
/// maintains rather than the batch.
fn without_version_properties(
    properties: &[(String, TypedProperty)],
) -> Vec<(String, TypedProperty)> {
    let mut kept: Vec<(String, TypedProperty)> = properties
        .iter()
        .filter(|(property, _)| !VERSION_PROPERTY_NAMES.contains(&property.as_str()))
        .cloned()
        .collect();
    kept.sort_by(|left, right| left.0.cmp(&right.0));
    kept
}
