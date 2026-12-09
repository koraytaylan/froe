//! `IndexDisabler` in a synchronous commit (`write-index-lifecycle.md`
//! §5, ID §5.5): raising `:disableIndexesOnNextCycle` on the reindex
//! branch, and acting on a flag stored before this commit on the
//! incremental branch of a definition without `async`.
//!
//! Every `supersedes` path is resolved from the repository root, whatever
//! the definition's owner (§4.1). The flag test reads the superseded
//! indexes in `after`; the action writes through the overlay and records
//! what it wrote, so a definition judged later in the commit reads the
//! new `type` or `declaringNodeTypes` (§2.6). A `/path/@type` entry
//! rewrites `declaringNodeTypes` in Java `HashSet` iteration order.

use crate::content::node::NodeState;
use crate::index::{converting_strings, strict_boolean, strict_string};
use crate::java_hash::JavaHashSet;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::snapshot::node_at;
use crate::writer::content_edit::tree::names_property;

use super::{Cycle, record_action, write_property};

/// `IndexDisabler.DISABLE_INDEXES_ON_NEXT_CYCLE`.
const DISABLE_FLAG: &str = ":disableIndexesOnNextCycle";

/// What the disabler wrote into one definition earlier in this commit.
#[derive(Clone, Debug, Default)]
pub(super) struct Override {
    /// `type` was set to the `STRING` `disabled`.
    disabled: bool,
    /// `declaringNodeTypes` was rewritten to these `NAMES`.
    declaring_node_types: Option<Vec<String>>,
}

/// Whether the disabler set `type = disabled` on `index_path` in this
/// commit.
pub(super) fn is_disabled(cycle: &Cycle<'_, '_>, index_path: &str) -> bool {
    cycle
        .overrides
        .get(index_path)
        .is_some_and(|written| written.disabled)
}

/// The `declaringNodeTypes` the disabler wrote into `index_path` in this
/// commit, when it did.
pub(super) fn declaring_node_types<'cycle>(
    cycle: &'cycle Cycle<'_, '_>,
    index_path: &str,
) -> Option<&'cycle [String]> {
    cycle
        .overrides
        .get(index_path)
        .and_then(|written| written.declaring_node_types.as_deref())
}

/// A `supersedes` entry: a definition path, or `/path/@type` naming one of
/// its declaring node types.
enum Superseded {
    Index(String),
    NodeType { index: String, node_type: String },
}

fn parse(entry: &str) -> Superseded {
    match entry.rsplit_once('/') {
        Some((parent, last)) if last.starts_with('@') => Superseded::NodeType {
            index: if parent.is_empty() {
                "/".to_owned()
            } else {
                parent.to_owned()
            },
            node_type: last[1..].to_owned(),
        },
        _ => Superseded::Index(entry.to_owned()),
    }
}

/// `child(rootBuilder, path)` over `after`: the node, when every element
/// exists.
fn index_at<'provider>(
    cycle: &Cycle<'_, 'provider>,
    path: &str,
) -> EditResult<Option<NodeState<'provider>>> {
    let Ok(path) = ContentPath::parse(path) else {
        return Ok(None);
    };
    Ok(node_at(cycle.commit.after_root, &path)?)
}

/// `markDisableFlagIfRequired` (§5.1): raise the flag when an entry names
/// an index that still exists and is not strictly `disabled`, or a type
/// still among an index's `declaringNodeTypes`.
pub(super) fn mark_disable_flag_if_required(
    cycle: &mut Cycle<'_, '_>,
    index_path: &str,
    segments: &[String],
    node: &NodeState<'_>,
) -> EditResult<()> {
    let entries = converting_strings(node.property("supersedes")?.as_ref());
    let mut required = false;
    for entry in &entries {
        required |= match parse(entry) {
            Superseded::Index(path) => match index_at(cycle, &path)? {
                Some(index) => strict_string(index.property("type")?.as_ref()) != Some("disabled"),
                None => false,
            },
            Superseded::NodeType { index, node_type } => match index_at(cycle, &index)? {
                Some(index) => converting_strings(index.property("declaringNodeTypes")?.as_ref())
                    .contains(&node_type),
                None => false,
            },
        };
    }
    if required {
        write_property(
            &mut cycle.tree,
            segments,
            DISABLE_FLAG,
            Some(TypedProperty::single(TypedValue::Boolean(true))),
        )?;
        record_action(
            cycle,
            index_path,
            ":disableIndexesOnNextCycle = true: the superseded indexes are disabled by the next \
             commit",
        );
    }
    Ok(())
}

/// `disableOldIndexes` (§5.2): act on a flag stored before this commit.
pub(super) fn disable_old_indexes(
    cycle: &mut Cycle<'_, '_>,
    index_path: &str,
    segments: &[String],
    node: &NodeState<'_>,
) -> EditResult<()> {
    let Some(supersedes) = node.property("supersedes")? else {
        return Ok(());
    };
    if !strict_boolean(node.property(DISABLE_FLAG)?.as_ref()) {
        return Ok(());
    }
    let mut acted = Vec::new();
    for entry in converting_strings(Some(&supersedes)) {
        let done = match parse(&entry) {
            Superseded::Index(path) => disable_index(cycle, &path)?,
            Superseded::NodeType { index, node_type } => {
                remove_declaring_type(cycle, &index, &node_type)?
            }
        };
        if done {
            acted.push(entry);
        }
    }
    if !acted.is_empty() {
        write_property(&mut cycle.tree, segments, DISABLE_FLAG, None)?;
        record_action(
            cycle,
            index_path,
            format!("disabled the superseded {}", acted.join(", ")),
        );
    }
    Ok(())
}

/// The overlay segments of an absolute path.
fn segments_of(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|element| !element.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A plain entry: `type = "disabled"` on an index that exists.
fn disable_index(cycle: &mut Cycle<'_, '_>, path: &str) -> EditResult<bool> {
    if index_at(cycle, path)?.is_none() {
        return Ok(false);
    }
    write_property(
        &mut cycle.tree,
        &segments_of(path),
        "type",
        Some(TypedProperty::single(TypedValue::String(
            "disabled".to_owned(),
        ))),
    )?;
    cycle.overrides.entry(path.to_owned()).or_default().disabled = true;
    Ok(true)
}

/// A `/path/@type` entry: the type removed from `declaringNodeTypes`,
/// the rest written back as `NAMES` in `HashSet` order.
fn remove_declaring_type(
    cycle: &mut Cycle<'_, '_>,
    path: &str,
    node_type: &str,
) -> EditResult<bool> {
    let Some(index) = index_at(cycle, path)? else {
        return Ok(false);
    };
    let current = match declaring_node_types(cycle, path) {
        Some(written) => written.to_vec(),
        None => match index.property("declaringNodeTypes")? {
            Some(property) => converting_strings(Some(&property)),
            None => return Ok(false),
        },
    };
    let mut set = JavaHashSet::new();
    for name in current {
        set.insert(name);
    }
    if !set.remove(node_type) {
        return Ok(false);
    }
    let remaining: Vec<String> = set.iter().map(str::to_owned).collect();
    write_property(
        &mut cycle.tree,
        &segments_of(path),
        "declaringNodeTypes",
        Some(names_property(remaining.clone())),
    )?;
    cycle
        .overrides
        .entry(path.to_owned())
        .or_default()
        .declaring_node_types = Some(remaining);
    Ok(true)
}
