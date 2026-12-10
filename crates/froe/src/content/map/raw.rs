//! Map records as Oak's segment writer sees them when it updates a map:
//! each record's shape with the record identifiers of its keys, values and
//! buckets (`MapRecord.getEntry`, `getEntries`, `getBuckets`, `size`).

use super::{
    BUCKETS_PER_LEVEL, DIFF_HEAD, LEVEL_SHIFT, MAXIMUM_LEVEL, MAXIMUM_WALK_LENGTH, SIZE_MASK,
    interpolation_search, walk_too_long,
};
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::hashing::map_entry_hash;
use crate::segment::record::RecordIdentifier;

/// One stored entry: its decoded key, the hash stored beside it, and the
/// key and value records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawEntry {
    pub(crate) name: String,
    pub(crate) hash: u32,
    pub(crate) key: RecordIdentifier,
    pub(crate) value: RecordIdentifier,
}

/// One map record.
#[derive(Clone, Debug)]
pub(crate) enum RawMap {
    /// Entries in storage order.
    Leaf { level: u32, entries: Vec<RawEntry> },
    /// The 32 buckets, absent ones `None`.
    Branch {
        level: u32,
        buckets: Vec<Option<RecordIdentifier>>,
    },
    /// One entry overlaid on the base map.
    Diff {
        entry: RawEntry,
        base: RecordIdentifier,
    },
}

/// Reads the map record `identifier`.
pub(crate) fn read(provider: &dyn SegmentProvider, identifier: RecordIdentifier) -> Result<RawMap> {
    let view = provider.segment(identifier.segment)?;
    let number = identifier.record_number;
    let head = view.read_u32(number, 0)?;
    if head == DIFF_HEAD {
        let key = view.read_record_identifier(number, 8, 0)?;
        return Ok(RawMap::Diff {
            entry: RawEntry {
                name: provider.string(key)?.as_ref().to_owned(),
                hash: view.read_u32(number, 4)?,
                key,
                value: view.read_record_identifier(number, 8, 1)?,
            },
            base: view.read_record_identifier(number, 8, 2)?,
        });
    }
    let size = head & SIZE_MASK;
    let level = head >> LEVEL_SHIFT;
    if size > BUCKETS_PER_LEVEL && level < MAXIMUM_LEVEL {
        let bitmap = view.read_u32(number, 4)?;
        let mut buckets = Vec::with_capacity(BUCKETS_PER_LEVEL as usize);
        let mut position = 0;
        for index in 0..BUCKETS_PER_LEVEL {
            if bitmap & (1 << index) == 0 {
                buckets.push(None);
            } else {
                buckets.push(Some(view.read_record_identifier(number, 8, position)?));
                position += 1;
            }
        }
        return Ok(RawMap::Branch { level, buckets });
    }
    let size = size as usize;
    let identifiers_base = 4 + size * 4;
    let mut entries = Vec::with_capacity(size);
    for position in 0..size {
        let key = view.read_record_identifier(number, identifiers_base, position * 2)?;
        entries.push(RawEntry {
            name: provider.string(key)?.as_ref().to_owned(),
            hash: view.read_u32(number, 4 + position * 4)?,
            key,
            value: view.read_record_identifier(number, identifiers_base, position * 2 + 1)?,
        });
    }
    Ok(RawMap::Leaf { level, entries })
}

/// `MapRecord.size()`: a diff reports its base's.
pub(crate) fn size(provider: &dyn SegmentProvider, identifier: RecordIdentifier) -> Result<u64> {
    super::map_size(provider, identifier)
}

/// `MapRecord.getEntries()` in storage order, a diff's entry replacing the
/// base entry whose key record it shares.
pub(crate) fn entries(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
) -> Result<Vec<RawEntry>> {
    let mut entries = Vec::new();
    collect(provider, identifier, 0, &mut entries)?;
    Ok(entries)
}

fn collect(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    depth: u32,
    into: &mut Vec<RawEntry>,
) -> Result<()> {
    if depth > MAXIMUM_WALK_LENGTH {
        return Err(walk_too_long(identifier));
    }
    match read(provider, identifier)? {
        RawMap::Leaf { entries, .. } => into.extend(entries),
        RawMap::Branch { buckets, .. } => {
            for bucket in buckets.into_iter().flatten() {
                collect(provider, bucket, depth + 1, into)?;
            }
        }
        RawMap::Diff { entry, base } => {
            let start = into.len();
            collect(provider, base, depth + 1, into)?;
            if let Some(replaced) = into[start..].iter_mut().find(|old| old.key == entry.key) {
                replaced.value = entry.value;
            }
        }
    }
    Ok(())
}

/// `MapRecord.getEntry(name)`, `name` a tree name (a Java-only one finds
/// the entry froe wrote for its Java string, as [`super::map_entry`]).
pub(crate) fn entry(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    name: &str,
) -> Result<Option<RawEntry>> {
    let hash = map_entry_hash(name);
    let stored = crate::java_name::stored_form(name);
    let mut current = identifier;
    for _ in 0..MAXIMUM_WALK_LENGTH {
        match read(provider, current)? {
            RawMap::Diff { entry, base } => {
                if entry.hash == hash && entry.name == *stored {
                    return Ok(Some(entry));
                }
                current = base;
            }
            RawMap::Branch { level, buckets, .. } => {
                let shift = (32i32 - (level.cast_signed() + 1) * 5) & 31;
                let index = ((hash.cast_signed() >> shift) & 0x1F).cast_unsigned() as usize;
                match buckets[index] {
                    Some(bucket) => current = bucket,
                    None => return Ok(None),
                }
            }
            RawMap::Leaf { level, entries } => {
                let found = interpolation_search(
                    entries.len(),
                    level,
                    hash,
                    |position| Ok(entries[position].hash),
                    |position| {
                        Ok(crate::hashing::compare_utf16_strings(
                            &entries[position].name,
                            &stored,
                        ))
                    },
                )?;
                return Ok(found.map(|position| entries[position].clone()));
            }
        }
    }
    Err(walk_too_long(identifier))
}

/// Whether some entry of the map shares its key with another, or is stored
/// under a hash other than its key's: a map Oak's writer updates in ways a
/// fresh map of its entries would not reproduce.
pub(crate) fn is_irregular(entries: &[RawEntry]) -> bool {
    let mut names = std::collections::HashSet::with_capacity(entries.len());
    entries.iter().any(|entry| {
        !names.insert(entry.name.as_str()) || entry.hash != map_entry_hash(&entry.name)
    })
}
