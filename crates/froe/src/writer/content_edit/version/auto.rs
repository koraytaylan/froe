//! Automatic versioning (`write-versioning.md` §5.2–§5.4): which
//! versionable nodes a batch versions, and in which order they are checked
//! out before its content commits and checked in after them.
//!
//! **A** holds the versionable nodes whose frozen state differs between
//! the batch's start `S₀` and the end of its content commits `S₁`; **R**
//! the checked-in ones Oak would refuse an edit because of, which a trial
//! run of the content commits records instead of failing on. Both are
//! identified by `jcr:uuid`, so a moved versionable is judged where it
//! went.

use std::collections::BTreeMap;

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::writer::content_edit::changes::{NodeChange, for_each_node_change};
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::snapshot::{node_at, typed_property};
use crate::writer::content_edit::tree::ContentChange;

use super::frozen::frozen_states_differ;
use super::view::{boolean_value, identifier_of_state, is_versionable_state, path_of_identifier};
use super::{CheckedIn, IS_CHECKED_OUT, internal_failure, not_referenceable};

/// A member of **W**.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Member {
    /// Its `jcr:uuid`.
    pub(crate) identifier: String,
    /// Its path in `S₀`.
    pub(crate) path_before: ContentPath,
    /// Its `jcr:isCheckedOut` in `S₀` (`c₀`).
    pub(crate) checked_out: bool,
}

/// Where each versionable node a change reaches is, by identifier, in
/// one state, and the paths whose ancestors were already walked.
#[derive(Default)]
struct Located {
    found: BTreeMap<String, ContentPath>,
    walked: std::collections::BTreeSet<String>,
}

/// The versionable nodes at or above `path` in the state rooted at
/// `root`, `node` being the one at `path`.
fn locate<'provider>(
    registry: &NodeTypeRegistry<'provider>,
    root: NodeState<'provider>,
    path: &ContentPath,
    node: Option<NodeState<'provider>>,
    found: &mut Located,
) -> Result<()> {
    let mut ancestor = path.parent();
    while let Some(current) = ancestor {
        if !found.walked.insert(current.as_str().to_owned()) {
            break;
        }
        ancestor = current.parent();
        if let Some(state) = node_at(root, &current)? {
            record(registry, &state, &current, found)?;
        }
    }
    match node {
        Some(node) => record(registry, &node, path, found),
        None => Ok(()),
    }
}

fn record(
    registry: &NodeTypeRegistry<'_>,
    node: &NodeState<'_>,
    path: &ContentPath,
    found: &mut Located,
) -> Result<()> {
    if is_versionable_state(registry, node)?
        && let Some(identifier) = identifier_of_state(node)?
    {
        found
            .found
            .entry(identifier)
            .or_insert_with(|| path.clone());
    }
    Ok(())
}

/// The `jcr:isCheckedOut` of a versionable node.
fn checked_out(node: &NodeState<'_>) -> Result<bool> {
    Ok(node
        .property(IS_CHECKED_OUT)?
        .is_none_or(|flag| boolean_value(&typed_property(flag))))
}

/// The versionable node with `identifier` in the state rooted at `root`:
/// at `hint` when it carries the identifier there, else where the `uuid`
/// index puts it.
fn find<'provider>(
    registry: &NodeTypeRegistry<'provider>,
    root: NodeState<'provider>,
    identifier: &str,
    hint: Option<&ContentPath>,
) -> Result<Option<(ContentPath, NodeState<'provider>)>> {
    let matches = |node: &NodeState<'_>| -> Result<bool> {
        Ok(identifier_of_state(node)?.as_deref() == Some(identifier)
            && is_versionable_state(registry, node)?)
    };
    if let Some(hint) = hint
        && let Some(node) = node_at(root, hint)?
        && matches(&node)?
    {
        return Ok(Some((hint.clone(), node)));
    }
    if let Some(path) = path_of_identifier(root, identifier)?
        && let Some(node) = node_at(root, &path)?
        && matches(&node)?
    {
        return Ok(Some((path, node)));
    }
    Ok(None)
}

/// **A** (§5.2): the versionable nodes, existing in both `S₀` (the
/// content root `before`) and `S₁` (`after`), whose frozen state the
/// `changes` between them altered.
pub(crate) fn changed_versionables<'provider>(
    provider: &'provider dyn SegmentProvider,
    before: NodeState<'provider>,
    after: NodeState<'provider>,
    changes: &[ContentChange],
) -> EditResult<Vec<Member>> {
    let registry = NodeTypeRegistry::new(&after)?;
    let mut in_before = Located::default();
    let mut in_after = Located::default();
    for_each_node_change(
        provider,
        changes,
        |change: NodeChange<'provider>| -> EditResult<()> {
            if change.is_hidden() {
                return Ok(());
            }
            locate(
                &registry,
                before,
                &change.path,
                change.before,
                &mut in_before,
            )?;
            locate(&registry, after, &change.path, change.after, &mut in_after)?;
            Ok(())
        },
    )?;
    let mut candidates: BTreeMap<String, (Option<ContentPath>, Option<ContentPath>)> =
        BTreeMap::new();
    for (identifier, path) in in_before.found {
        candidates.entry(identifier).or_default().0 = Some(path);
    }
    for (identifier, path) in in_after.found {
        candidates.entry(identifier).or_default().1 = Some(path);
    }
    let mut members = Vec::new();
    for (identifier, (path_before, path_after)) in candidates {
        let hint_before = path_before.as_ref().or(path_after.as_ref());
        let hint_after = path_after.as_ref().or(path_before.as_ref());
        let Some((path_before, node_before)) = find(&registry, before, &identifier, hint_before)?
        else {
            continue;
        };
        let Some((path_after, node_after)) = find(&registry, after, &identifier, hint_after)?
        else {
            continue;
        };
        if frozen_states_differ(
            provider,
            &registry,
            node_before,
            node_after,
            &path_before,
            &path_after,
            &identifier,
        )? {
            members.push(Member {
                checked_out: checked_out(&node_before)?,
                identifier,
                path_before,
            });
        }
    }
    Ok(members)
}

/// **R** (§5.2): the checked-in nodes the trial run recorded, located in
/// `S₀` (the content root `before`).
pub(crate) fn checked_in_members(
    before: NodeState<'_>,
    recorded: &[CheckedIn],
) -> EditResult<Vec<Member>> {
    let registry = NodeTypeRegistry::new(&before)?;
    let mut members = Vec::new();
    for checked_in in recorded {
        // Oak's check-out of it would enter it in `VersionEditor`, whose
        // `getOrCreateVersionHistory` reads `uuidFromNode`.
        let Some(identifier) = &checked_in.identifier else {
            return Err(not_referenceable(&checked_in.path));
        };
        // Content commits only ever add checked-out versionables (version
        // operations precede them), so a checked-in one the trial met was
        // at the batch's start, under its identifier.
        let Some((path, node)) = find(&registry, before, identifier, Some(&checked_in.path))?
        else {
            return Err(internal_failure(
                &checked_in.path,
                "a checked-in node the trial run recorded is not at the batch's start",
            ));
        };
        members.push(Member {
            checked_out: checked_out(&node)?,
            identifier: identifier.clone(),
            path_before: path,
        });
    }
    Ok(members)
}

/// **W** = **A** ∪ **R**, by identifier, in `S₀` path order.
pub(crate) fn union(changed: Vec<Member>, checked_in: Vec<Member>) -> Vec<Member> {
    let mut members: Vec<Member> = Vec::new();
    for member in changed.into_iter().chain(checked_in) {
        if !members
            .iter()
            .any(|existing| existing.identifier == member.identifier)
        {
            members.push(member);
        }
    }
    members.sort_by(|left, right| path_order(&left.path_before, &right.path_before));
    members
}

/// Ascending path order, segment by segment.
pub(crate) fn path_order(left: &ContentPath, right: &ContentPath) -> std::cmp::Ordering {
    left.segments().cmp(right.segments())
}

/// The members to check in after the content commits (§5.4 step 4): each
/// that exists and is versionable in `S₁` (the content root `after`),
/// with its path there, deepest first, ties in ascending path order.
pub(crate) fn check_in_order(
    after: NodeState<'_>,
    members: &[Member],
) -> Result<Vec<(Member, ContentPath)>> {
    let registry = NodeTypeRegistry::new(&after)?;
    let mut found = Vec::new();
    for member in members {
        if let Some((path, _)) = find(
            &registry,
            after,
            &member.identifier,
            Some(&member.path_before),
        )? {
            found.push((member.clone(), path));
        }
    }
    found.sort_by(|(_, left), (_, right)| {
        right
            .segments()
            .count()
            .cmp(&left.segments().count())
            .then_with(|| path_order(left, right))
    });
    Ok(found)
}
