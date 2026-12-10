//! Oak's update of a stored child map, record for record:
//! `DefaultSegmentWriter.writeMap(base, changes)` and `writeMapBucket`
//! (oak-segment-tar 1.90.0).
//!
//! froe writes a changed node's children as a fresh map, which holds the
//! same entries as Oak's update of the stored map as long as every stored
//! entry is found by its own key. A map where two entries share one key,
//! or an entry is stored under a hash other than its key's (a name only
//! Java held, `crate::java_name`), is different: Oak keeps such entries
//! where it does not touch them — a diff record over the map, a bucket of
//! a branch left as it is — and drops or rehashes them where it rebuilds
//! a leaf in memory, keyed by the decoded names. Such a map is updated
//! here as Oak updates it.

use crate::content::map::raw::{self, RawMap};
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::hashing::map_entry_hash;
use crate::java_name;
use crate::segment::record::RecordIdentifier;
use crate::writer::record_writer::{RecordWriter, SegmentSink};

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
    let mut base = base;
    if let RawMap::Diff { entry, base: inner } = raw::read(provider, base)? {
        let units = java_name::java_units(&entry.name);
        if !changes
            .iter()
            .any(|(name, _)| java_name::java_units(name) == units)
        {
            changes.push((entry.name, Some(entry.value)));
        }
        base = inner;
    }
    if let [(name, Some(value))] = changes.as_slice()
        && let Some(found) = raw::entry(provider, base, name)?
    {
        if found.value == *value {
            return Ok(base);
        }
        return writer.write_map_diff(map_entry_hash(name), found.key, *value, base);
    }
    let mut entries = Vec::with_capacity(changes.len());
    for (name, value) in changes {
        let key = match raw::entry(provider, base, &name)? {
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
    let node = bucket(provider, Some(Node::Stored(base)), entries, 0)?
        .unwrap_or_else(|| unreachable!("level 0 always has a map"));
    write(writer, node)
}

/// `writeMapBucket(base, entries, level)`.
fn bucket(
    provider: &dyn SegmentProvider,
    base: Option<Node>,
    entries: Vec<Entry>,
    level: u32,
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
        if entries.len() <= BUCKETS || level == MAXIMUM_LEVEL {
            return Ok(Some(leaf(level, entries)));
        }
        let size = entries.len() as u64;
        let mut buckets = Vec::with_capacity(BUCKETS);
        for changes in split(entries, level) {
            buckets.push(bucket(provider, None, changes, level + 1)?);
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
    match raw::read(provider, identifier)? {
        RawMap::Branch { buckets: old, .. } => {
            let mut buckets = Vec::with_capacity(BUCKETS);
            let mut size = 0;
            for (old, changes) in old.into_iter().zip(split(entries, level)) {
                let updated = bucket(provider, old.map(Node::Stored), changes, level + 1)?;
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
                    None => bucket(provider, None, Vec::new(), level),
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
            let mut map: Vec<(Vec<u16>, Entry)> = Vec::new();
            for entry in node_entries(provider, &Node::Stored(identifier))? {
                put(&mut map, entry);
            }
            for entry in entries {
                if entry.value.is_none() {
                    let units = java_name::java_units(&entry.name);
                    map.retain(|(kept, _)| *kept != units);
                } else {
                    put(&mut map, entry);
                }
            }
            bucket(
                provider,
                None,
                map.into_iter().map(|(_, entry)| entry).collect(),
                level,
            )
        }
    }
}

/// `HashMap.put` by Java string: a later value replaces an earlier one.
fn put(map: &mut Vec<(Vec<u16>, Entry)>, entry: Entry) {
    let units = java_name::java_units(&entry.name);
    match map.iter_mut().find(|(kept, _)| *kept == units) {
        Some((_, kept)) => *kept = entry,
        None => map.push((units, entry)),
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
            #[expect(clippy::cast_possible_truncation, reason = "a map size fits 29 bits")]
            let size = size as u32;
            writer.write_map_branch_of(level, size, &written)
        }
    }
}
