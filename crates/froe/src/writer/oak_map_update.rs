//! Oak's update of a stored child map, record for record:
//! `DefaultSegmentWriter.writeMap(base, changes)` and `writeMapBucket`
//! (oak-segment-tar 1.90.0).
//!
//! Replacing one child writes a diff over the existing map. Other updates
//! copy only changed bucket paths, sharing every untouched record. This
//! also preserves Oak's handling of irregular keys: a rebuilt leaf merges
//! and rehashes decoded names, untouched buckets keep their original keys.

use std::collections::{BTreeMap, HashSet};

use crate::content::map::raw::{self, RawMap};
use crate::content::map::{map_entries, map_entry_records};
use crate::content::provider::SegmentProvider;
use crate::error::{Error, Result};
use crate::hashing::map_entry_hash;
use crate::java_name;
use crate::segment::record::RecordIdentifier;
use crate::writer::record_writer::{ChildNodesToWrite, RecordWriter, SegmentSink};

/// `MapRecord.BUCKETS_PER_LEVEL`.
const BUCKETS: usize = 32;

/// `MapRecord.MAX_NUMBER_OF_LEVELS`.
const MAXIMUM_LEVEL: u32 = 7;

/// A `MapEntry`: its name (a decoded key, or the tree name of the Java
/// string a change names), hash, key record and value (`None` deletes).
#[derive(Clone, Debug)]
struct Entry {
    name: String,
    hash: u32,
    key: RecordIdentifier,
    value: Option<RecordIdentifier>,
}

/// A map record of the result: a stored one, or one to write.
#[derive(Clone, Debug)]
enum Node {
    Stored(RecordIdentifier),
    Leaf {
        level: u32,
        entries: Vec<Entry>,
    },
    Branch {
        level: u32,
        size: u64,
        buckets: Vec<Option<Node>>,
    },
}

/// `writeMap(base, changes)`: the stored map `base` updated by `changes`,
/// each a tree name and its new value (`None` removes it), in any order
/// (Oak's `HashMap`; no result depends on it).
pub(crate) fn update_map<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    writer: &mut RecordWriter<Sink>,
    base: RecordIdentifier,
    mut changes: Vec<(String, Option<RecordIdentifier>)>,
) -> Result<RecordIdentifier> {
    // Oak emits at most one diff. Fold even a chain from another writer
    // without stacking a new diff or overwriting a newer change.
    let base = raw::unfold_diffs(provider, base, |key, value| {
        let units = java_name::java_units(key);
        if !changes
            .iter()
            .any(|(name, _)| java_name::java_units(name) == units)
        {
            changes.push((key.to_owned(), Some(value)));
        }
    })?;
    if let [(name, Some(value))] = changes.as_slice()
        && let Some(found) = map_entry_records(provider, base, name)?
    {
        if found.value == *value {
            return Ok(base);
        }
        return writer.write_map_diff(map_entry_hash(name), found.key, *value, base);
    }
    let mut entries = Vec::with_capacity(changes.len());
    for (name, value) in changes {
        let key = match map_entry_records(provider, base, &name)? {
            Some(found) => Some(found.key),
            None if value.is_some() => Some(writer.write_string(&java_name::stored_form(&name))?),
            None => None,
        };
        if let Some(key) = key {
            entries.push(Entry {
                hash: map_entry_hash(&name),
                name,
                key,
                value,
            });
        }
    }
    let mut ancestors = HashSet::new();
    let node = bucket(
        provider,
        Some(Node::Stored(base)),
        entries,
        0,
        &mut ancestors,
    )?
    .unwrap_or_else(|| unreachable!("level 0 always has a map"));
    write(writer, node)
}

/// Oak's `writeNode` keeps a map while
/// `ModifiedNodeState.getChildNodeCount` — the stored size, less the
/// removed names it finds, plus the added ones — stays above one, and
/// otherwise writes the template of `getChildNodeEntries()`.
pub(crate) fn updated_children<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    writer: &mut RecordWriter<Sink>,
    map: RecordIdentifier,
    edits: &crate::writer::commit::ChildEdits,
) -> Result<ChildNodesToWrite> {
    // Only a removal can reduce arity. Avoid even a lookup per edit when
    // the declared count already proves that a valid map must stay many.
    let removals = edits.values().filter(|value| value.is_none()).count() as u64;
    let update = |writer: &mut RecordWriter<Sink>| {
        let changes = edits
            .iter()
            .map(|(name, edit)| (name.clone(), *edit))
            .collect();
        update_map(provider, writer, map, changes).map(ChildNodesToWrite::ManyExistingMap)
    };
    if raw::size(provider, map)? > removals + 1 {
        return update(writer);
    }

    // Before dropping the map, count actual entries, including duplicates.
    // A declared size alone must never authorize dropping surviving names.
    let stored = map_entries(provider, map)?;
    let mut count = stored.len() as i64;
    for (name, edit) in edits {
        let exists = map_entry_records(provider, map, name)?.is_some();
        match (edit, exists) {
            (None, true) => count -= 1,
            (Some(_), false) => count += 1,
            _ => {}
        }
    }
    if count > 1 {
        return update(writer);
    }
    if count < 1 {
        return Ok(ChildNodesToWrite::Zero);
    }
    // `Template`: the first of `getChildNodeNames()` — the stored names no
    // edit names, then the edited children that remain — and the child
    // `getChildNode` finds by it. A count of one over entries the edits
    // all removed (two of one key counted once) leaves no name: Oak's
    // `iterator().next()` throws (observed: JspRun E5).
    let surviving = stored
        .iter()
        .find_map(|entry| {
            (!edits.contains_key(&entry.name)).then(|| (entry.name.clone(), entry.value))
        })
        .or_else(|| {
            edits
                .iter()
                .find_map(|(name, edit)| edit.map(|node| (name.clone(), node)))
        });
    let Some((name, stored_value)) = surviving else {
        return Err(crate::error::Error::IndexingStopped {
            rule: None,
            exception: Some("java.util.NoSuchElementException".to_owned()),
            details: String::new(),
        });
    };
    let node = match edits.get(&name) {
        Some(Some(node)) => *node,
        _ => map_entry_records(provider, map, &name)?.map_or(stored_value, |entry| entry.value),
    };
    Ok(ChildNodesToWrite::One { name, node })
}

/// `writeMapBucket(base, entries, level)`.
fn bucket(
    provider: &dyn SegmentProvider,
    base: Option<Node>,
    entries: Vec<Entry>,
    level: u32,
    ancestors: &mut HashSet<RecordIdentifier>,
) -> Result<Option<Node>> {
    if entries.is_empty() {
        return Ok(match base {
            Some(base) => Some(base),
            None if level == 0 => Some(Node::Leaf {
                level,
                entries: Vec::new(),
            }),
            None => None,
        });
    }
    let Some(base) = base else {
        let entries: Vec<Entry> = entries
            .into_iter()
            .filter(|entry| entry.value.is_some())
            .collect();
        if entries.len() <= BUCKETS || level >= MAXIMUM_LEVEL {
            return Ok(Some(leaf(level, entries)));
        }
        let size = entries.len() as u64;
        let mut buckets = Vec::with_capacity(BUCKETS);
        for changes in split(entries, level) {
            buckets.push(bucket(provider, None, changes, level + 1, ancestors)?);
        }
        return Ok(Some(Node::Branch {
            level,
            size,
            buckets,
        }));
    };
    let Node::Stored(identifier) = base else {
        unreachable!("a stored map's buckets are stored")
    };
    if !ancestors.insert(identifier) {
        return Err(Error::InvalidFormat {
            details: format!("stored child map {identifier} contains a record cycle"),
        });
    }
    let updated = bucket_stored(provider, identifier, entries, level, ancestors);
    ancestors.remove(&identifier);
    updated
}

fn bucket_stored(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    entries: Vec<Entry>,
    level: u32,
    ancestors: &mut HashSet<RecordIdentifier>,
) -> Result<Option<Node>> {
    match raw::read(provider, identifier)? {
        RawMap::Branch { buckets: old, .. } => {
            if level >= MAXIMUM_LEVEL {
                return Err(Error::InvalidFormat {
                    details: format!(
                        "stored child map {identifier} has a branch at level {level}, exceeding \
                         maximum {MAXIMUM_LEVEL}"
                    ),
                });
            }
            let mut buckets = Vec::with_capacity(BUCKETS);
            let mut size = 0;
            for (old, changes) in old.into_iter().zip(split(entries, level)) {
                let updated = bucket(
                    provider,
                    old.map(Node::Stored),
                    changes,
                    level + 1,
                    ancestors,
                )?;
                if let Some(updated) = &updated {
                    size += node_size(provider, updated)?;
                }
                buckets.push(updated);
            }
            let count = buckets.iter().flatten().count();
            if size > BUCKETS as u64 {
                Ok(Some(Node::Branch {
                    level,
                    size,
                    buckets,
                }))
            } else if count <= 1 {
                match buckets.into_iter().flatten().next() {
                    Some(only) => Ok(Some(only)),
                    None => bucket(provider, None, Vec::new(), level, ancestors),
                }
            } else {
                let mut list = Vec::new();
                for remaining in buckets.iter().flatten() {
                    list.extend(node_entries(provider, remaining)?);
                }
                Ok(Some(leaf(level, list)))
            }
        }
        // A leaf: rebuilt in a `HashMap` keyed by the decoded names, the
        // later of two entries of one key replacing the earlier.
        RawMap::Leaf { .. } | RawMap::Diff { .. } => {
            // A small leaf may receive a large batch of new children.
            // Index Java string units so that merging them is O(n log n).
            let mut map = BTreeMap::new();
            for entry in node_entries(provider, &Node::Stored(identifier))? {
                map.insert(java_name::java_units(&entry.name), entry);
            }
            for entry in entries {
                let units = java_name::java_units(&entry.name);
                if entry.value.is_none() {
                    map.remove(&units);
                } else {
                    map.insert(units, entry);
                }
            }
            bucket(
                provider,
                None,
                map.into_values().collect(),
                level,
                ancestors,
            )
        }
    }
}

/// The entries split by their bucket at `level`.
fn split(entries: Vec<Entry>, level: u32) -> Vec<Vec<Entry>> {
    let mut buckets = vec![Vec::new(); BUCKETS];
    for entry in entries {
        buckets[bucket_index(entry.hash, level)].push(entry);
    }
    buckets
}

/// `MapRecord.getBucketIndex`: five hash bits, the shift distance masked
/// as Java masks it.
fn bucket_index(hash: u32, level: u32) -> usize {
    let shift = (32 - (level.cast_signed() + 1) * 5) & 31;
    ((hash.cast_signed() >> shift) & 0x1F).cast_unsigned() as usize
}

/// `writeMapLeaf`'s order (`MapEntry.compareTo`): hash, Java string, then
/// the value's record identifier.
fn leaf(level: u32, mut entries: Vec<Entry>) -> Node {
    entries.sort_by(|first, second| {
        first
            .hash
            .cmp(&second.hash)
            .then_with(|| crate::hashing::compare_utf16_strings(&first.name, &second.name))
            .then_with(|| match (first.value, second.value) {
                (Some(first), Some(second)) => first.oak_order(&second),
                _ => std::cmp::Ordering::Equal,
            })
    });
    Node::Leaf { level, entries }
}

/// `MapRecord.size()`.
fn node_size(provider: &dyn SegmentProvider, node: &Node) -> Result<u64> {
    Ok(match node {
        Node::Stored(identifier) => raw::size(provider, *identifier)?,
        Node::Leaf { entries, .. } => entries.len() as u64,
        Node::Branch { size, .. } => *size,
    })
}

/// `MapRecord.getEntries()` of a record as read back: each entry keyed by
/// its decoded name and hashed from it, as `MapEntry.getHash` does — a
/// bucket written in this update included.
fn node_entries(provider: &dyn SegmentProvider, node: &Node) -> Result<Vec<Entry>> {
    Ok(match node {
        Node::Stored(identifier) => raw::entries(provider, *identifier)?
            .into_iter()
            .map(|entry| Entry {
                hash: map_entry_hash(&entry.name),
                name: entry.name,
                key: entry.key,
                value: Some(entry.value),
            })
            .collect(),
        Node::Leaf { entries, .. } => entries
            .iter()
            .map(|entry| {
                let name = java_name::stored_form(&entry.name).into_owned();
                Entry {
                    hash: map_entry_hash(&name),
                    name,
                    ..entry.clone()
                }
            })
            .collect(),
        Node::Branch { buckets, .. } => {
            let mut all = Vec::new();
            for bucket in buckets.iter().flatten() {
                all.extend(node_entries(provider, bucket)?);
            }
            all
        }
    })
}

fn write<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    node: Node,
) -> Result<RecordIdentifier> {
    match node {
        Node::Stored(identifier) => Ok(identifier),
        Node::Leaf { level, entries } => {
            let mut prepared: Vec<(u32, String, RecordIdentifier, RecordIdentifier)> = entries
                .into_iter()
                .filter_map(|entry| {
                    entry
                        .value
                        .map(|value| (entry.hash, entry.name, entry.key, value))
                })
                .collect();
            writer.write_map_leaf(&mut prepared, level)
        }
        Node::Branch {
            level,
            size,
            buckets,
        } => {
            let mut written = Vec::with_capacity(BUCKETS);
            for bucket in buckets {
                written.push(match bucket {
                    Some(bucket) => Some(write(writer, bucket)?),
                    None => None,
                });
            }
            writer.write_map_branch_of(level, size, &written)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::updated_children;
    use crate::content::provider::tests::MemorySegmentProvider;
    use crate::hashing::map_entry_hash;
    use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
    use crate::segment::record::RecordIdentifier;
    use crate::writer::commit::ChildEdits;
    use crate::writer::record_writer::ChildNodesToWrite;
    use crate::writer::record_writer::test_support::new_writer;

    fn small_string_record(text: &str) -> Vec<u8> {
        let mut bytes = vec![text.len() as u8];
        bytes.extend_from_slice(text.as_bytes());
        bytes
    }

    fn identifier_bytes(record_number: u32) -> [u8; 6] {
        let mut bytes = [0u8; 6];
        bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
        bytes
    }

    fn raw_leaf_record(entries: &[(u32, u32, u32)]) -> Vec<u8> {
        let mut sorted = entries.to_vec();
        sorted.sort_by_key(|&(hash, _, _)| hash);
        let mut bytes = (sorted.len() as u32).to_be_bytes().to_vec();
        for &(hash, _, _) in &sorted {
            bytes.extend_from_slice(&hash.to_be_bytes());
        }
        for &(_, key, value) in &sorted {
            bytes.extend_from_slice(&identifier_bytes(key));
            bytes.extend_from_slice(&identifier_bytes(value));
        }
        bytes
    }

    #[test]
    fn removing_sibling_of_hash_mismatched_child_keeps_surviving_entry_without_panic() {
        let segment = data_segment_identifier(1);
        let mismatched_hash = map_entry_hash("weird") ^ 0x1234_5678;
        let normal_hash = map_entry_hash("normal");
        assert_ne!(mismatched_hash, map_entry_hash("weird"));

        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("weird")),
                    (2, 4, small_string_record("normal")),
                    (3, 4, small_string_record("weird-node")),
                    (4, 4, small_string_record("normal-node")),
                    (
                        10,
                        0,
                        raw_leaf_record(&[(mismatched_hash, 1, 3), (normal_hash, 2, 4)]),
                    ),
                ],
            ),
        );
        let map = RecordIdentifier::new(segment, 10);
        let edits = ChildEdits::from([("normal".to_owned(), None)]);
        let mut writer = new_writer();

        let result = updated_children(&provider, &mut writer, map, &edits).expect("no panic");
        assert!(matches!(
            result,
            ChildNodesToWrite::One { ref name, node }
                if name == "weird" && node == RecordIdentifier::new(segment, 3)
        ));
    }

    fn raw_branch_record(level: u32, size: u32, bitmap: u32, buckets: &[u32]) -> Vec<u8> {
        let head = (level << 29) | size;
        let mut bytes = head.to_be_bytes().to_vec();
        bytes.extend_from_slice(&bitmap.to_be_bytes());
        for &bucket in buckets {
            bytes.extend_from_slice(&identifier_bytes(bucket));
        }
        bytes
    }

    fn name_for_buckets(b0: usize, b1: usize, b2: usize) -> String {
        for candidate in 0u32.. {
            let name = format!("k{candidate}");
            let hash = map_entry_hash(&name);
            if super::bucket_index(hash, 0) == b0
                && super::bucket_index(hash, 1) == b1
                && super::bucket_index(hash, 2) == b2
            {
                return name;
            }
        }
        unreachable!()
    }

    #[test]
    fn incremental_branch_rejects_a_size_that_would_overwrite_level_bits() {
        let segment = data_segment_identifier(1);
        let mut provider = MemorySegmentProvider::default();
        // Keep bucket zero by identifier. Its declared size plus the new
        // bucket must not spill into the branch head's level bits.
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("value")),
                    (10, 1, raw_branch_record(0, 33, 1, &[11])),
                    (11, 1, raw_branch_record(1, (1 << 29) - 1, 0, &[])),
                ],
            ),
        );
        let map = RecordIdentifier::new(segment, 10);
        let value = RecordIdentifier::new(segment, 1);
        let edits = ChildEdits::from([(name_for_buckets(1, 0, 0), Some(value))]);
        let result = updated_children(&provider, &mut new_writer(), map, &edits);
        assert!(
            matches!(result, Err(crate::error::Error::InvalidFormat { details }) if details.contains("MAX_SIZE"))
        );
    }

    #[test]
    fn update_map_rejects_self_referential_branch_cycle_without_stack_overflow() {
        let segment = data_segment_identifier(1);
        let mut provider = MemorySegmentProvider::default();
        // Root branch (record 10, level 0) -> bucket 0 points to branch 11.
        // Branch 11 (stored level 2) -> bucket 0 points to itself (11), bucket 1 is None.
        // A key with (b0=0, b1=0, b2=1) passes `raw::entry` (hits None at bucket 1 of
        // stored level 2) and enters `bucket()` at level 0 -> level 1 (11) -> level 2 (11).
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("val")),
                    (10, 1, raw_branch_record(0, 33, 1, &[11])),
                    (11, 1, raw_branch_record(2, 33, 1, &[11])),
                ],
            ),
        );
        let base = RecordIdentifier::new(segment, 10);
        let value = RecordIdentifier::new(segment, 1);
        let key = name_for_buckets(0, 0, 1);
        let mut writer = new_writer();

        let error = super::update_map(&provider, &mut writer, base, vec![(key, Some(value))])
            .expect_err("self-referential RawMap::Branch cycle must be rejected");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
        assert!(
            error.to_string().contains("record cycle"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn bucket_rejects_excessive_branch_level_and_allows_sibling_dag_sharing() {
        let segment = data_segment_identifier(1);
        let key_a = name_for_buckets(0, 0, 0);
        let key_b = name_for_buckets(1, 0, 0);
        let hash_a = map_entry_hash(&key_a);
        let hash_b = map_entry_hash(&key_b);

        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record(&key_a)),
                    (2, 4, small_string_record("node-a")),
                    (3, 4, small_string_record(&key_b)),
                    (4, 4, small_string_record("node-b")),
                    (10, 1, raw_branch_record(0, 34, 0b11, &[11, 11])),
                    (11, 2, raw_leaf_record(&[(hash_a, 1, 2), (hash_b, 3, 4)])),
                ],
            ),
        );
        let base = RecordIdentifier::new(segment, 10);
        let value = RecordIdentifier::new(segment, 2);

        // 1. Sibling buckets pointing to the same leaf record (DAG sharing) succeed.
        let mut writer = new_writer();
        let updated = super::update_map(
            &provider,
            &mut writer,
            base,
            vec![
                (name_for_buckets(0, 1, 0), Some(value)),
                (name_for_buckets(1, 1, 0), Some(value)),
            ],
        );
        assert!(
            updated.is_ok(),
            "sibling DAG sharing must succeed: {updated:?}"
        );

        // 2. Branch at level >= MAXIMUM_LEVEL is rejected.
        let mut ancestors = std::collections::HashSet::new();
        let entry = super::Entry {
            name: key_a,
            hash: hash_a,
            key: RecordIdentifier::new(segment, 1),
            value: Some(value),
        };
        let depth_err = super::bucket(
            &provider,
            Some(super::Node::Stored(base)),
            vec![entry],
            super::MAXIMUM_LEVEL,
            &mut ancestors,
        )
        .expect_err("branch at MAXIMUM_LEVEL must be rejected");
        assert!(
            matches!(depth_err, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {depth_err:?}"
        );
    }
}
