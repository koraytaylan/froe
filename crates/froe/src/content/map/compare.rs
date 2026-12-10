//! `MapRecord.compare` (`oak-segment-tar` 1.90.0): the order in which a
//! segment store's diff reports the changed entries of two child maps.
//!
//! Oak's diff of two segment node states hands every changed child to the
//! `NodeStateDiff` in this order, and a commit hook that collects into a
//! Java `HashMap` (`PermissionHook`) keeps whichever of two puts under one
//! key comes last, and orders a bucket's colliding keys by insertion: the
//! order decides what is written. It is deterministic — hash order, with a
//! diff record's own entry reported after the rest of its base.

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::content::template::ChildNodeArity;
use crate::error::Result;
use crate::hashing::{compare_utf16_strings, map_entry_hash};
use crate::segment::record::RecordIdentifier;

use super::{
    BUCKETS_PER_LEVEL, DIFF_HEAD, LEVEL_SHIFT, MAXIMUM_LEVEL, SIZE_MASK, map_entries, map_entry,
};

/// One entry the diff reports: added (`before` is `None`), deleted
/// (`after` is `None`) or changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MapChange {
    /// The entry's key.
    pub(crate) name: String,
    /// The value before, absent for an addition.
    pub(crate) before: Option<RecordIdentifier>,
    /// The value after, absent for a deletion.
    pub(crate) after: Option<RecordIdentifier>,
}

/// The changes from the map `before` to the map `after`, in the order
/// `after.compare(before, diff)` reports them.
pub(crate) fn compare_maps(
    provider: &dyn SegmentProvider,
    before: RecordIdentifier,
    after: RecordIdentifier,
) -> Result<Vec<MapChange>> {
    let mut changes = Vec::new();
    compare(provider, before, after, &mut changes)?;
    Ok(changes)
}

/// `MapRecord.compare`, appending to `changes`.
fn compare(
    provider: &dyn SegmentProvider,
    before: RecordIdentifier,
    after: RecordIdentifier,
    changes: &mut Vec<MapChange>,
) -> Result<()> {
    if before == after {
        return Ok(());
    }
    let after_view = provider.segment(after.segment)?;
    let after_head = after_view.read_u32(after.record_number, 0)?;
    if after_head == DIFF_HEAD {
        return compare_diff(provider, after, before, Side::After, changes);
    }
    let before_view = provider.segment(before.segment)?;
    let before_head = before_view.read_u32(before.record_number, 0)?;
    if before_head == DIFF_HEAD {
        return compare_diff(provider, before, after, Side::Before, changes);
    }
    if is_branch(before_head) && is_branch(after_head) {
        let before_buckets = buckets(provider, before)?;
        let after_buckets = buckets(provider, after)?;
        for (before_bucket, after_bucket) in before_buckets.into_iter().zip(after_buckets) {
            match (before_bucket, after_bucket) {
                (before_bucket, after_bucket) if before_bucket == after_bucket => {}
                (None, Some(after_bucket)) => {
                    for entry in map_entries(provider, after_bucket)? {
                        changes.push(MapChange {
                            name: entry.name,
                            before: None,
                            after: Some(entry.value),
                        });
                    }
                }
                (Some(before_bucket), None) => {
                    for entry in map_entries(provider, before_bucket)? {
                        changes.push(MapChange {
                            name: entry.name,
                            before: Some(entry.value),
                            after: None,
                        });
                    }
                }
                (Some(before_bucket), Some(after_bucket)) => {
                    compare(provider, before_bucket, after_bucket, changes)?;
                }
                (None, None) => {}
            }
        }
        return Ok(());
    }
    // Both enumerated and merged by (unsigned hash, then `String.compareTo`).
    let before_entries = map_entries(provider, before)?;
    let after_entries = map_entries(provider, after)?;
    let (mut b, mut a) = (0, 0);
    while b < before_entries.len() || a < after_entries.len() {
        let order = match (before_entries.get(b), after_entries.get(a)) {
            (None, _) => std::cmp::Ordering::Greater,
            (_, None) => std::cmp::Ordering::Less,
            (Some(old), Some(new)) => map_entry_hash(&old.name)
                .cmp(&map_entry_hash(&new.name))
                .then_with(|| compare_utf16_strings(&old.name, &new.name)),
        };
        match order {
            std::cmp::Ordering::Less => {
                let old = &before_entries[b];
                changes.push(MapChange {
                    name: old.name.clone(),
                    before: Some(old.value),
                    after: None,
                });
                b += 1;
            }
            std::cmp::Ordering::Equal => {
                let (old, new) = (&before_entries[b], &after_entries[a]);
                if old.value != new.value {
                    changes.push(MapChange {
                        name: old.name.clone(),
                        before: Some(old.value),
                        after: Some(new.value),
                    });
                }
                b += 1;
                a += 1;
            }
            std::cmp::Ordering::Greater => {
                let new = &after_entries[a];
                changes.push(MapChange {
                    name: new.name.clone(),
                    before: None,
                    after: Some(new.value),
                });
                a += 1;
            }
        }
    }
    Ok(())
}

/// Which side of the comparison a diff record is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

/// `MapRecord.compare` where `diff` (on `side`) is a diff record: the
/// changes between its base and `other` without the overlaid key's —
/// except an addition (`diff` after) or a deletion (`diff` before) of it,
/// which pass — then the key's own change, if any.
fn compare_diff(
    provider: &dyn SegmentProvider,
    diff: RecordIdentifier,
    other: RecordIdentifier,
    side: Side,
    changes: &mut Vec<MapChange>,
) -> Result<()> {
    let view = provider.segment(diff.segment)?;
    let key = provider
        .string(view.read_record_identifier(diff.record_number, 8, 0)?)?
        .to_string();
    let value = view.read_record_identifier(diff.record_number, 8, 1)?;
    let base = view.read_record_identifier(diff.record_number, 8, 2)?;
    let mut inner = Vec::new();
    match side {
        Side::After => compare(provider, other, base, &mut inner)?,
        Side::Before => compare(provider, base, other, &mut inner)?,
    }
    changes.extend(inner.into_iter().filter(|change| {
        change.name != key
            || match side {
                Side::After => change.after.is_none(),
                Side::Before => change.before.is_none(),
            }
    }));
    let counterpart = map_entry(provider, other, &key)?;
    if counterpart == Some(value) {
        return Ok(());
    }
    let (before, after) = match side {
        Side::After => (counterpart, Some(value)),
        Side::Before => (Some(value), counterpart),
    };
    changes.push(MapChange {
        name: key,
        before,
        after,
    });
    Ok(())
}

/// `MapRecord.isBranch` over a head word that is not a diff's.
fn is_branch(head: u32) -> bool {
    head != DIFF_HEAD
        && (head & SIZE_MASK) > BUCKETS_PER_LEVEL
        && (head >> LEVEL_SHIFT) < MAXIMUM_LEVEL
}

/// `MapRecord.getBuckets`: the 32 buckets of a branch, `None` where the
/// bitmap has no bit.
fn buckets(
    provider: &dyn SegmentProvider,
    branch: RecordIdentifier,
) -> Result<Vec<Option<RecordIdentifier>>> {
    let view = provider.segment(branch.segment)?;
    let bitmap = view.read_u32(branch.record_number, 4)?;
    let mut position = 0;
    let mut buckets = Vec::with_capacity(BUCKETS_PER_LEVEL as usize);
    for index in 0..BUCKETS_PER_LEVEL {
        if bitmap & (1 << index) == 0 {
            buckets.push(None);
        } else {
            buckets.push(Some(view.read_record_identifier(
                branch.record_number,
                8,
                position,
            )?));
            position += 1;
        }
    }
    Ok(buckets)
}

/// One child the node diff reports, with its states on each side.
pub(crate) type ChildChange<'provider> = (
    String,
    Option<NodeState<'provider>>,
    Option<NodeState<'provider>>,
);

/// The child section of `SegmentNodeState.compareAgainstBaseState`: the
/// children of `after` that differ from `before`'s, in the order Oak's
/// diff reports them, by the two templates' child arity.
pub(crate) fn child_node_changes<'provider>(
    before: &NodeState<'provider>,
    after: &NodeState<'provider>,
) -> Result<Vec<ChildChange<'provider>>> {
    let provider = after.provider();
    let mut changes: Vec<ChildChange<'provider>> = Vec::new();
    if before.record_identifier() == after.record_identifier() {
        return Ok(changes);
    }
    let before_arity = before.template()?.child_arity.clone();
    let after_arity = after.template()?.child_arity.clone();
    match (&before_arity, &after_arity) {
        (_, ChildNodeArity::Zero) => {
            for (name, child) in before.child_node_entries()? {
                changes.push((name, Some(child), None));
            }
        }
        (_, ChildNodeArity::One { child_name }) => {
            let after_child = NodeState::new(provider, after.child_map_identifier()?);
            let before_child = before.child_node(child_name)?;
            match &before_child {
                None => changes.push((child_name.clone(), None, Some(after_child))),
                Some(old) if old.record_identifier() != after_child.record_identifier() => {
                    changes.push((child_name.clone(), Some(*old), Some(after_child)));
                }
                Some(_) => {}
            }
            let before_differs = match &before_arity {
                ChildNodeArity::Many => true,
                ChildNodeArity::Zero => false,
                ChildNodeArity::One { .. } => before_child.is_none(),
            };
            if before_differs {
                for (name, child) in before.child_node_entries()? {
                    if name != *child_name {
                        changes.push((name, Some(child), None));
                    }
                }
            }
        }
        (ChildNodeArity::Zero, ChildNodeArity::Many) => {
            for (name, child) in after.child_node_entries()? {
                changes.push((name, None, Some(child)));
            }
        }
        (ChildNodeArity::One { child_name }, ChildNodeArity::Many) => {
            let before_child = NodeState::new(provider, before.child_map_identifier()?);
            let mut removed = true;
            for (name, child) in after.child_node_entries()? {
                if name == *child_name {
                    removed = false;
                    if child.record_identifier() != before_child.record_identifier() {
                        changes.push((name, Some(before_child), Some(child)));
                    }
                } else {
                    changes.push((name, None, Some(child)));
                }
            }
            if removed {
                changes.push((child_name.clone(), Some(before_child), None));
            }
        }
        (ChildNodeArity::Many, ChildNodeArity::Many) => {
            let state = |record: Option<RecordIdentifier>| {
                record.map(|record| NodeState::new(provider, record))
            };
            for change in compare_maps(
                provider,
                before.child_map_identifier()?,
                after.child_map_identifier()?,
            )? {
                changes.push((change.name, state(change.before), state(change.after)));
            }
        }
    }
    Ok(changes)
}
