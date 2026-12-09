//! What the commit's editors write into the content they validate, before
//! the indexes see it (`write-session-semantics.md` §7, §8):
//!
//! * `TypeEditor` gives every reported node without a `NAME`
//!   `jcr:primaryType` its parent's default child type (§8.2) — the
//!   defaults are computed, top-down, by the hook stage that validated
//!   against them;
//! * `AtomicCounterEditor`, synchronous in the pinned deployment (a segment
//!   store with no `Clusterable` service), consolidates an added `LONG`
//!   `oak:increment` on a `mix:atomicCounter` node into `:oak-counter-`,
//!   `:rev-` and `oak:counter`, and removes it (§7.2).
//!
//! Both read only the commit's own diff, so they run over the written
//! segment and rewrite what they change; the hidden counter properties are
//! froe's own bookkeeping as much as Oak's.

use std::collections::BTreeMap;

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::provider::SegmentProvider;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::changes::for_each_node_change;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::record_writer::{RecordWriter, SegmentSink};

use super::{ContentChange, EditTree, WrittenContent, set_primary_type_of, set_property};

/// The property a client sets to increment a counter.
const INCREMENT: &str = "oak:increment";
/// The consolidated counter value.
const COUNTER: &str = "oak:counter";
/// `AtomicCounterEditor`'s hidden sum, with a `null` instance id.
const HIDDEN_COUNTER: &str = ":oak-counter-";
/// `AtomicCounterEditor`'s hidden revision, with a `null` instance id.
const HIDDEN_REVISION: &str = ":rev-";

/// The editors' writes over one written segment.
pub(crate) struct CommitWrites<'writes> {
    /// The default primary type of each reported node that had none, by
    /// path.
    pub(crate) defaults: &'writes BTreeMap<String, String>,
    /// The changes the segment's content write made.
    pub(crate) changes: &'writes [ContentChange],
}

/// A single `LONG` value.
fn long_value(property: Option<&PropertyState>) -> Option<i64> {
    match property.map(|property| &property.values) {
        Some(PropertyValues::Single(PropertyValue::Long(value))) => Some(*value),
        _ => None,
    }
}

/// One counter `AtomicCounterEditor` consolidates.
struct Counter {
    path: ContentPath,
    increment: i64,
}

/// The counters of the diff: an `oak:increment` the diff reports as
/// *added* — the node arrived, or it did not carry one before — that is a
/// single `LONG`, on a node whose `NAMES` `jcr:mixinTypes` lists
/// `mix:atomicCounter`.
fn counters(provider: &dyn SegmentProvider, changes: &[ContentChange]) -> EditResult<Vec<Counter>> {
    let mut found = Vec::new();
    for_each_node_change(provider, changes, |change| -> EditResult<()> {
        let Some(after) = &change.after else {
            return Ok(());
        };
        let Some(increment) = after.property(INCREMENT)? else {
            return Ok(());
        };
        if let Some(before) = &change.before
            && before.property(INCREMENT)?.is_some()
        {
            return Ok(());
        }
        let template = after.template()?;
        let counted = template.has_mixin_types
            && template
                .mixin_types
                .iter()
                .any(|mixin| mixin == "mix:atomicCounter");
        if let (true, Some(increment)) = (counted, long_value(Some(&increment))) {
            found.push(Counter {
                path: change.path.clone(),
                increment,
            });
        }
        Ok(())
    })?;
    Ok(found)
}

/// A parent and its typeless children, each with its default type.
type TypelessChildren<'defaults> = (ContentPath, Vec<(String, &'defaults str)>);

/// Where the default types land. `TypeEditor.childNodeChanged` gives a
/// typeless child its parent's default for its name and sets it on its own
/// builder — the parent's (`oak-core` 1.90.0): the child stays without a
/// type, which its own editor reads as the default, and the parent's
/// `jcr:primaryType` becomes the default of its last typeless child in
/// stored order (task 1210, interop case R-5).
fn parent_writes(
    provider: &dyn SegmentProvider,
    root: RecordIdentifier,
    defaults: &BTreeMap<String, String>,
) -> EditResult<Vec<(ContentPath, String)>> {
    let mut by_parent: BTreeMap<String, TypelessChildren<'_>> = BTreeMap::new();
    for (path, default) in defaults {
        let path = ContentPath::parse(path).unwrap_or_else(|_| ContentPath::root());
        let (Some(parent), Some(name)) = (path.parent(), path.name()) else {
            continue;
        };
        by_parent
            .entry(parent.as_str().to_owned())
            .or_insert_with(|| (parent.clone(), Vec::new()))
            .1
            .push((name.to_owned(), default.as_str()));
    }
    let mut writes = Vec::new();
    for (parent, children) in by_parent.into_values() {
        let mut chosen = children[0].1;
        if children.iter().any(|(_, default)| *default != chosen) {
            let stored = crate::writer::content_edit::snapshot::node_at(
                NodeState::new(provider, root),
                &parent,
            )?
            .ok_or_else(|| missing(&parent))?;
            for (name, _) in stored.child_node_entries()? {
                if let Some((_, default)) = children.iter().find(|(child, _)| *child == name) {
                    chosen = default;
                }
            }
        }
        writes.push((parent, chosen.to_owned()));
    }
    Ok(writes)
}

/// Applies the editors' writes over the segment written at `head` (content
/// root `root`); `None` when they change nothing.
pub(crate) fn commit_writes<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    head: RecordIdentifier,
    root: RecordIdentifier,
    pending: &CommitWrites<'_>,
    values: &mut SessionValues,
    writer: &mut RecordWriter<Sink>,
) -> EditResult<Option<WrittenContent>> {
    let counters = counters(provider, pending.changes)?;
    if pending.defaults.is_empty() && counters.is_empty() {
        return Ok(None);
    }
    let mut tree = EditTree::over_root(provider, head, root)?;
    for (path, default) in parent_writes(provider, root, pending.defaults)? {
        let segments: Vec<&str> = path.segments().collect();
        let node = tree
            .node_at_segments(&segments, false)?
            .ok_or_else(|| missing(&path))?;
        set_primary_type_of(provider, node, &default)?;
    }
    for counter in counters {
        let stored = crate::writer::content_edit::snapshot::node_at(
            NodeState::new(provider, root),
            &counter.path,
        )?
        .ok_or_else(|| missing(&counter.path))?;
        let hidden = long_value(stored.property(HIDDEN_COUNTER)?.as_ref())
            .unwrap_or(0)
            .wrapping_add(counter.increment);
        let revision = long_value(stored.property(HIDDEN_REVISION)?.as_ref())
            .unwrap_or(0)
            .wrapping_add(1);
        let mut sum = hidden;
        for property in stored.stored_properties()? {
            if property.name.starts_with(HIDDEN_COUNTER)
                && property.name != HIDDEN_COUNTER
                && property.property_type == PropertyType::Long
                && let Some(value) = long_value(Some(&property))
            {
                sum = sum.wrapping_add(value);
            }
        }
        let segments: Vec<&str> = counter.path.segments().collect();
        let node = tree
            .node_at_segments(&segments, false)?
            .ok_or_else(|| missing(&counter.path))?;
        let long = |value| Some(TypedProperty::single(TypedValue::Long(value)));
        set_property(provider, node, HIDDEN_COUNTER, long(hidden))?;
        set_property(provider, node, HIDDEN_REVISION, long(revision))?;
        set_property(provider, node, INCREMENT, None)?;
        set_property(provider, node, COUNTER, long(sum))?;
        values.counter(&counter.path, COUNTER, sum);
    }
    Ok(tree.write(writer)?)
}

fn missing(path: &ContentPath) -> EditError {
    EditError::rule(
        "TypeEditor",
        path.as_str(),
        "a node the commit reported is missing from what it wrote",
    )
}
