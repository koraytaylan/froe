//! Oak's segment writer over one node's children, for the authorizable
//! roots a name only Java holds lands under ([`crate::java_name`]):
//! `DefaultSegmentWriter.writeNode`'s template or `writeChildNodes`, then
//! `writeMap` and `writeMapBucket` (oak-segment-tar 1.90.0).
//!
//! The writer stores a key as its decoded stored form but hashes the entry
//! from the Java string it was given, and every later write that rebuilds
//! a leaf keys the old entries by their decoded name and hashes them anew.
//! So where an entry stands — under which hash, in which bucket, beside
//! which namesake — depends on every write of the map since the session
//! started; this module replays them. An entry is *found* by a name when
//! `MapRecord.getEntry` of that Java string returns it.
//!
//! When a branch's buckets merge back into one leaf, two entries can share
//! a hash and a key — the folder a cut left and a namesake. `MapEntry`
//! orders them by their values' record identifiers, and the interpolation
//! search of `getEntry` finds whichever its probe lands on. froe writes
//! the records, so it decides that order as one of Oak's draws would:
//! a stored value before every new one, new values in the order written
//! (the commit's writer then draws its segments after the stored values'
//! and in order, [`crate::writer::record_writer::RecordWriter::order_segments_after`]).

use std::collections::BTreeMap;

use crate::content::map::{MapLayout, interpolation_search};
use crate::error::{Error, Result};
use crate::hashing::map_entry_hash;
use crate::java_name;
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::RecordIdentifier;
use crate::writer::record_writer::{RecordWriter, SegmentSink};

/// `MapRecord.BUCKETS_PER_LEVEL`.
const BUCKETS: usize = 32;

/// `MapRecord.MAX_NUMBER_OF_LEVELS`.
const MAXIMUM_LEVEL: u32 = 7;

/// One stored entry: the key as the reader decodes it, the hash the
/// writer stored, the overlay child holding the entry's node, and the
/// value's record when it is the stored one (`None` for a value the
/// session writes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) name: String,
    pub(super) hash: u32,
    pub(super) child: String,
    pub(super) record: Option<RecordIdentifier>,
}

/// A map record.
#[derive(Clone, Debug)]
pub(super) enum Record {
    Leaf {
        level: u32,
        entries: Vec<Entry>,
    },
    Branch {
        level: u32,
        buckets: Vec<Option<Record>>,
    },
    Diff {
        entry: Entry,
        base: Box<Record>,
    },
}

/// A node's children as written: the template's (none or one) or a map.
#[derive(Clone, Debug)]
pub(super) enum Children {
    Template(Option<Entry>),
    Map(Record),
}

/// A change the writer applies: the Java string (an overlay name, or a
/// decoded key), the overlay child holding the new node (`None` for a
/// removal) and the value's stored record, if it is one.
pub(super) type Change = (String, Option<String>, Option<RecordIdentifier>);

impl Children {
    /// The stored children of a node, as the reader sees them.
    pub(super) fn stored(arity: Option<&str>, layout: Option<MapLayout>) -> Self {
        match (arity, layout) {
            (_, Some(layout)) => Self::Map(Record::stored(layout)),
            (Some(name), None) => Self::Template(Some(entry_named(name, name))),
            (None, None) => Self::Template(None),
        }
    }

    /// The entry `getChildNode(key)` finds, `key` being an overlay name.
    pub(super) fn find(&self, key: &str) -> Option<&Entry> {
        match self {
            Self::Template(entry) => entry.as_ref().filter(|entry| same_java(&entry.name, key)),
            Self::Map(record) => record.find(key),
        }
    }

    /// The entries in storage order.
    pub(super) fn entries(&self) -> Vec<Entry> {
        match self {
            Self::Template(entry) => entry.iter().cloned().collect(),
            Self::Map(record) => record.entries(),
        }
    }

    /// Whether the entry is the one its decoded name finds.
    pub(super) fn is_found(&self, entry: &Entry) -> bool {
        self.find(&entry.name) == Some(entry)
    }

    /// `writeNode` of the node whose base children are `self`: `keys` its
    /// builder's touched children (the `nodes` map, in its order), `present`
    /// the children it has.
    pub(super) fn write(&self, keys: &[String], present: &[String]) -> Self {
        let after = present.len();
        let mut changes: Vec<Change> = Vec::new();
        for key in keys {
            let exists = present.contains(key);
            if exists {
                changes.push((key.clone(), Some(key.clone()), None));
            } else if self.find(key).is_some() {
                changes.push((key.clone(), None, None));
            }
        }
        if let Self::Map(record) = self
            && record.size() > 1
            && after > 1
        {
            // `writeChildNodes` against the base map.
            return Self::Map(record.write(changes));
        }
        match after {
            0 => Self::Template(None),
            1 => {
                let child = &present[0];
                Self::Template(Some(entry_named(&java_name::stored_form(child), child)))
            }
            _ => {
                // A fresh map of `getChildNodeEntries()`: the base entries
                // no key names, then the existing keys, one per name.
                let mut pending = Vec::new();
                for entry in self.entries() {
                    if !keys.iter().any(|key| same_java(&entry.name, key)) {
                        put(&mut pending, entry.name, entry.child, entry.record);
                    }
                }
                for key in keys.iter().filter(|key| present.contains(key)) {
                    put(&mut pending, key.clone(), key.clone(), None);
                }
                Self::Map(
                    write_bucket(None, pending, 0)
                        .unwrap_or_else(|| unreachable!("level 0 always has a map")),
                )
            }
        }
    }

    /// The same children with each entry's overlay child renamed.
    pub(super) fn renamed(&self, rename: &dyn Fn(&Entry) -> String) -> Self {
        match self {
            Self::Template(entry) => Self::Template(entry.as_ref().map(|entry| Entry {
                child: rename(entry),
                ..entry.clone()
            })),
            Self::Map(record) => Self::Map(record.renamed(rename)),
        }
    }
}

impl Record {
    fn stored(layout: MapLayout) -> Self {
        match layout {
            MapLayout::Leaf { level, entries } => Self::Leaf {
                level,
                entries: entries
                    .into_iter()
                    .map(|(name, hash, value)| Entry {
                        child: name.clone(),
                        name,
                        hash,
                        record: Some(value),
                    })
                    .collect(),
            },
            MapLayout::Branch { level, buckets } => Self::Branch {
                level,
                buckets: buckets
                    .into_iter()
                    .map(|bucket| bucket.map(Self::stored))
                    .collect(),
            },
            MapLayout::Diff {
                entry: (name, hash, value),
                base,
            } => Self::Diff {
                entry: Entry {
                    child: name.clone(),
                    name,
                    hash,
                    record: Some(value),
                },
                base: Box::new(Self::stored(*base)),
            },
        }
    }

    fn size(&self) -> usize {
        match self {
            Self::Leaf { entries, .. } => entries.len(),
            Self::Branch { buckets, .. } => buckets.iter().flatten().map(Self::size).sum(),
            Self::Diff { base, .. } => base.size(),
        }
    }

    /// `MapRecord.getEntry` of the Java string `key` stands for.
    fn find(&self, key: &str) -> Option<&Entry> {
        let hash = map_entry_hash(key);
        match self {
            Self::Diff { entry, base } => {
                if entry.hash == hash && same_java(&entry.name, key) {
                    Some(entry)
                } else {
                    base.find(key)
                }
            }
            Self::Leaf { level, entries } => {
                let units = java_name::java_units(key);
                interpolation_search(
                    entries.len(),
                    *level,
                    hash,
                    |position| Ok(entries[position].hash),
                    |position| {
                        Ok(entries[position]
                            .name
                            .encode_utf16()
                            .cmp(units.iter().copied()))
                    },
                )
                .unwrap_or_else(|_| unreachable!("an in-memory leaf reads without failing"))
                .map(|position| &entries[position])
            }
            Self::Branch { level, buckets } => buckets[bucket_index(hash, *level)]
                .as_ref()
                .and_then(|bucket| bucket.find(key)),
        }
    }

    /// `MapRecord.getEntries()`: a diff's entry replaces its base's.
    fn entries(&self) -> Vec<Entry> {
        match self {
            Self::Leaf { entries, .. } => entries.clone(),
            Self::Branch { buckets, .. } => {
                buckets.iter().flatten().flat_map(Self::entries).collect()
            }
            // The entry the diff's key finds, which holds its key record.
            Self::Diff { entry, base } => {
                let mut replaced = base.find(&entry.name).cloned();
                base.entries()
                    .into_iter()
                    .map(|old| {
                        if replaced.as_ref() == Some(&old) {
                            replaced = None;
                            entry.clone()
                        } else {
                            old
                        }
                    })
                    .collect()
            }
        }
    }

    /// `writeMap(base, changes)`.
    fn write(&self, mut changes: Vec<Change>) -> Self {
        let mut base = self;
        if let Self::Diff { entry, base: inner } = self {
            if !changes
                .iter()
                .any(|(key, _, _)| same_java(&entry.name, key))
            {
                changes.push((entry.name.clone(), Some(entry.child.clone()), entry.record));
            }
            base = inner;
        }
        // One change of a key the map holds: a diff record, which keeps
        // every other entry where it stands. (A touched child is always
        // rewritten, so its value never equals the old one.)
        if let [(key, Some(child), record)] = changes.as_slice()
            && let Some(found) = base.find(key)
        {
            return Self::Diff {
                entry: Entry {
                    name: found.name.clone(),
                    hash: map_entry_hash(&found.name),
                    child: child.clone(),
                    record: *record,
                },
                base: Box::new(base.clone()),
            };
        }
        let mut pending = Vec::new();
        for (key, child, record) in changes {
            if child.is_some() || base.find(&key).is_some() {
                pending.push(Pending {
                    java: key,
                    child,
                    record,
                });
            }
        }
        write_bucket(Some(base.clone()), pending, 0)
            .unwrap_or_else(|| unreachable!("level 0 always has a map"))
    }

    fn renamed(&self, rename: &dyn Fn(&Entry) -> String) -> Self {
        let entry = |entry: &Entry| Entry {
            child: rename(entry),
            ..entry.clone()
        };
        match self {
            Self::Leaf { level, entries } => Self::Leaf {
                level: *level,
                entries: entries.iter().map(entry).collect(),
            },
            Self::Branch { level, buckets } => Self::Branch {
                level: *level,
                buckets: buckets
                    .iter()
                    .map(|bucket| bucket.as_ref().map(|bucket| bucket.renamed(rename)))
                    .collect(),
            },
            Self::Diff { entry: diff, base } => Self::Diff {
                entry: entry(diff),
                base: Box::new(base.renamed(rename)),
            },
        }
    }
}

/// A `MapEntry` to write: its Java string, its node (`None` removes) and
/// the value's stored record, if it is one.
#[derive(Clone, Debug)]
struct Pending {
    java: String,
    child: Option<String>,
    record: Option<RecordIdentifier>,
}

/// `HashMap.put` by Java string.
fn put(pending: &mut Vec<Pending>, java: String, child: String, record: Option<RecordIdentifier>) {
    match pending.iter_mut().find(|entry| entry.java == java) {
        Some(entry) => {
            entry.child = Some(child);
            entry.record = record;
        }
        None => pending.push(Pending {
            java,
            child: Some(child),
            record,
        }),
    }
}

/// `writeMapBucket(base, entries, level)`.
fn write_bucket(base: Option<Record>, entries: Vec<Pending>, level: u32) -> Option<Record> {
    if entries.is_empty() {
        return match base {
            Some(base) => Some(base),
            None if level == 0 => Some(Record::Leaf {
                level,
                entries: Vec::new(),
            }),
            None => None,
        };
    }
    match base {
        None => {
            let entries: Vec<Pending> = entries
                .into_iter()
                .filter(|entry| entry.child.is_some())
                .collect();
            if entries.len() <= BUCKETS || level == MAXIMUM_LEVEL {
                return Some(leaf(level, entries));
            }
            let mut split = vec![Vec::new(); BUCKETS];
            for entry in entries {
                split[bucket_index(map_entry_hash(&entry.java), level)].push(entry);
            }
            let buckets = split
                .into_iter()
                .map(|bucket| write_bucket(None, bucket, level + 1))
                .collect();
            Some(Record::Branch { level, buckets })
        }
        Some(Record::Branch {
            buckets: old_buckets,
            ..
        }) => {
            let mut split = vec![Vec::new(); BUCKETS];
            for entry in entries {
                split[bucket_index(map_entry_hash(&entry.java), level)].push(entry);
            }
            let mut buckets = Vec::with_capacity(BUCKETS);
            for (old, changes) in old_buckets.into_iter().zip(split) {
                buckets.push(write_bucket(old, changes, level + 1));
            }
            let size: usize = buckets.iter().flatten().map(Record::size).sum();
            let count = buckets.iter().flatten().count();
            if size > BUCKETS {
                Some(Record::Branch { level, buckets })
            } else if count <= 1 {
                match buckets.into_iter().flatten().next() {
                    Some(bucket) => Some(bucket),
                    None => write_bucket(None, Vec::new(), level),
                }
            } else {
                let list = buckets
                    .iter()
                    .flatten()
                    .flat_map(Record::entries)
                    .map(|entry| Pending {
                        java: entry.name,
                        child: Some(entry.child),
                        record: entry.record,
                    })
                    .collect();
                Some(leaf(level, list))
            }
        }
        // A leaf (or a diff, which only stands at the top): rebuilt in
        // memory, its entries keyed by decoded name and hashed anew.
        Some(base) => {
            let mut map = Vec::new();
            for entry in base.entries() {
                put(&mut map, entry.name, entry.child, entry.record);
            }
            for entry in entries {
                match entry.child {
                    None => map.retain(|kept: &Pending| kept.java != entry.java),
                    Some(child) => put(&mut map, entry.java, child, entry.record),
                }
            }
            write_bucket(None, map, level)
        }
    }
}

/// `writeMapLeaf`: the entries sorted as `MapEntry.compareTo` sorts them —
/// hash, Java string, then the value's record identifier, which for two
/// entries of one hash and string puts a stored value before a new one
/// and new ones in the order they come (the order froe writes them in;
/// module documentation).
fn leaf(level: u32, entries: Vec<Pending>) -> Record {
    let mut keyed: Vec<(u32, Vec<u16>, usize, Entry)> = entries
        .into_iter()
        .enumerate()
        .map(|(position, entry)| {
            let hash = map_entry_hash(&entry.java);
            let units = java_name::java_units(&entry.java);
            let stored = java_name::stored_form(&entry.java).into_owned();
            let child = entry
                .child
                .unwrap_or_else(|| unreachable!("a removal never reaches a leaf"));
            (
                hash,
                units,
                position,
                Entry {
                    name: stored,
                    hash,
                    child,
                    record: entry.record,
                },
            )
        })
        .collect();
    keyed.sort_by(|left, right| {
        (left.0, &left.1).cmp(&(right.0, &right.1)).then_with(|| {
            match (left.3.record, right.3.record) {
                (Some(first), Some(second)) => first.oak_order(&second),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => left.2.cmp(&right.2),
            }
        })
    });
    Record::Leaf {
        level,
        entries: keyed.into_iter().map(|(_, _, _, entry)| entry).collect(),
    }
}

/// The largest segment holding a stored value tied with a new one in a
/// leaf of `children` — entries of one hash and key — and whether any
/// such tie exists: the commit's writer must then draw its segments after
/// that one, and in order.
pub(super) fn tie_floor(children: &Children) -> (bool, Option<SegmentIdentifier>) {
    let Children::Map(record) = children else {
        return (false, None);
    };
    let mut tied = false;
    let mut floor: Option<SegmentIdentifier> = None;
    record.visit_leaves(&mut |entries| {
        for pair in entries.windows(2) {
            if pair[0].hash != pair[1].hash || pair[0].name != pair[1].name {
                continue;
            }
            tied = true;
            for entry in pair {
                if let Some(record) = entry.record
                    && floor.is_none_or(|floor| {
                        record.segment.oak_order(&floor) == std::cmp::Ordering::Greater
                    })
                {
                    floor = Some(record.segment);
                }
            }
        }
    });
    (tied, floor)
}

impl Record {
    fn visit_leaves(&self, visit: &mut dyn FnMut(&[Entry])) {
        match self {
            Self::Leaf { entries, .. } => visit(entries),
            Self::Branch { buckets, .. } => {
                for bucket in buckets.iter().flatten() {
                    bucket.visit_leaves(visit);
                }
            }
            Self::Diff { base, .. } => base.visit_leaves(visit),
        }
    }
}

impl Children {
    /// The map, when the children are one.
    pub(super) fn map(&self) -> Option<&Record> {
        match self {
            Self::Template(_) => None,
            Self::Map(record) => Some(record),
        }
    }
}

impl Record {
    /// The overlay children of the entries whose values the session
    /// writes, every record's — a diff's base included.
    pub(super) fn written_children(&self) -> Vec<String> {
        let mut children = Vec::new();
        self.visit_entries(&mut |entry| {
            if entry.record.is_none() && !children.contains(&entry.child) {
                children.push(entry.child.clone());
            }
        });
        children
    }

    fn visit_entries(&self, visit: &mut dyn FnMut(&Entry)) {
        match self {
            Self::Leaf { entries, .. } => entries.iter().for_each(&mut *visit),
            Self::Branch { buckets, .. } => {
                for bucket in buckets.iter().flatten() {
                    bucket.visit_entries(visit);
                }
            }
            Self::Diff { entry, base } => {
                visit(entry);
                base.visit_entries(visit);
            }
        }
    }

    /// Writes the record as Oak's writes of the session left it: a stored
    /// value by its record, any other the overlay child's from `written`.
    pub(super) fn write_records<Sink: SegmentSink>(
        &self,
        writer: &mut RecordWriter<Sink>,
        written: &BTreeMap<String, RecordIdentifier>,
    ) -> Result<RecordIdentifier> {
        self.write_with_keys(writer, written, &mut Vec::new())
    }

    /// [`Self::write_records`], `keys` collecting each leaf entry's key
    /// record. Two entries of one key hold distinct key records, as the
    /// writes that stored them left them, and a diff names the key record
    /// of the entry its key finds: `MapRecord.getEntries` replaces only the
    /// entry holding that record.
    fn write_with_keys<Sink: SegmentSink>(
        &self,
        writer: &mut RecordWriter<Sink>,
        written: &BTreeMap<String, RecordIdentifier>,
        keys: &mut Vec<(Entry, RecordIdentifier)>,
    ) -> Result<RecordIdentifier> {
        let value = |entry: &Entry| match entry.record {
            Some(record) => Ok(record),
            None => written
                .get(&entry.child)
                .copied()
                .ok_or_else(|| Error::InvalidFormat {
                    details: format!("no written node for the map entry {:?}", entry.child),
                }),
        };
        match self {
            Self::Leaf { level, entries } => {
                let mut prepared = Vec::with_capacity(entries.len());
                for entry in entries {
                    let namesake = entries
                        .iter()
                        .filter(|other| other.name == entry.name)
                        .count()
                        > 1;
                    let key = if namesake {
                        writer.write_distinct_string(&entry.name)?
                    } else {
                        writer.write_string(&entry.name)?
                    };
                    keys.push((entry.clone(), key));
                    prepared.push((entry.hash, entry.name.clone(), key, value(entry)?));
                }
                writer.write_map_leaf(&mut prepared, *level)
            }
            Self::Branch { level, buckets } => {
                let mut identifiers = Vec::with_capacity(buckets.len());
                for bucket in buckets {
                    identifiers.push(match bucket {
                        Some(bucket) => Some(bucket.write_with_keys(writer, written, keys)?),
                        None => None,
                    });
                }
                #[expect(clippy::cast_possible_truncation, reason = "a map size fits 29 bits")]
                let size = self.size() as u32;
                writer.write_map_branch_of(*level, size, &identifiers)
            }
            Self::Diff { entry, base } => {
                let found = base.find(&entry.name).cloned();
                let base = base.write_with_keys(writer, written, keys)?;
                let key = match keys.iter().find(|(kept, _)| Some(kept) == found.as_ref()) {
                    Some((_, key)) => *key,
                    None => writer.write_string(&entry.name)?,
                };
                writer.write_map_diff(entry.hash, key, value(entry)?, base)
            }
        }
    }
}

/// An entry keyed by `name` holding the overlay child `child`.
fn entry_named(name: &str, child: &str) -> Entry {
    Entry {
        name: name.to_owned(),
        hash: map_entry_hash(name),
        child: child.to_owned(),
        record: None,
    }
}

/// `MapRecord.getBucketIndex`: five hash bits, the shift distance masked
/// as Java masks it.
fn bucket_index(hash: u32, level: u32) -> usize {
    let shift = (32 - (level as i32 + 1) * 5) & 31;
    #[expect(clippy::cast_possible_wrap, reason = "Java's int")]
    let index = ((hash as i32) >> shift) & 0x1F;
    #[expect(clippy::cast_sign_loss, reason = "masked to five bits")]
    let index = index as usize;
    index
}

/// Whether the decoded key `stored` equals the Java string the overlay
/// name `key` stands for.
fn same_java(stored: &str, key: &str) -> bool {
    !java_name::is_java_only(key) && stored == key
}

#[cfg(test)]
#[path = "oak_map_tests.rs"]
mod tests;
