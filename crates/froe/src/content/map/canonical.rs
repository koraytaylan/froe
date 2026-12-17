//! Storage-order enumeration with a proof that each decoded name resolves to its value.

use super::raw::{self, RawEntry, RawMap};
use super::{interpolation_search, walk_too_long};
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::hashing::{compare_utf16_strings, map_entry_hash};
use crate::segment::RecordIdentifier;
use std::collections::HashSet;

/// Visit ordinary trie leaves while checking the conditions on which Oak's
/// interpolation search depends. False means the caller must discard any
/// partial results. A diff overlay or level-six branch uses the general reader.
pub(crate) fn visit_entries(
    provider: &dyn SegmentProvider,
    root: RecordIdentifier,
    mut visit: impl FnMut(&str, RecordIdentifier) -> Result<bool>,
) -> Result<bool> {
    visit_record(provider, root, 0, 0, &mut HashSet::new(), &mut visit)
}

fn visit_record(
    provider: &dyn SegmentProvider,
    record: RecordIdentifier,
    depth: u32,
    prefix: u32,
    visited: &mut HashSet<RecordIdentifier>,
    visit: &mut impl FnMut(&str, RecordIdentifier) -> Result<bool>,
) -> Result<bool> {
    if !visited.insert(record) {
        return Err(walk_too_long(record));
    }
    match raw::read(provider, record)? {
        RawMap::Branch { level, buckets } if depth == level && level < 6 => {
            for (bucket, child) in buckets.into_iter().enumerate() {
                if let Some(child) = child
                    && !visit_record(
                        provider,
                        child,
                        depth + 1,
                        (prefix << 5) | bucket as u32,
                        visited,
                        visit,
                    )?
                {
                    return Ok(false);
                }
            }
        }
        RawMap::Leaf { level, entries } if depth == level => {
            if !resolved_leaf(&entries, depth, prefix)? {
                return Ok(false);
            }
            for entry in entries {
                if !visit(&entry.name, entry.value)? {
                    return Ok(false);
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn resolved_leaf(entries: &[RawEntry], depth: u32, prefix: u32) -> Result<bool> {
    // With this hash prefix every lookup takes precisely the visited buckets,
    // and every hash lies in the interpolation search's initial range.
    if entries.iter().any(|entry| {
        entry.hash != map_entry_hash(&entry.name)
            || (depth != 0 && entry.hash >> (32 - 5 * depth) != prefix)
            || crate::java_name::is_java_only(&entry.name)
    }) {
        return Ok(false);
    }
    let mut collision = false;
    for pair in entries.windows(2) {
        match pair[0].hash.cmp(&pair[1].hash) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal
                if compare_utf16_strings(&pair[0].name, &pair[1].name).is_lt() =>
            {
                collision = true;
            }
            _ => return Ok(false),
        }
    }
    // For ties, replay Oak's exact probes against this leaf in memory. Every
    // leaf on the fast path contains at most 32 entries.
    if collision {
        for (index, entry) in entries.iter().enumerate() {
            if interpolation_search(
                entries.len(),
                depth,
                entry.hash,
                |i| Ok(entries[i].hash),
                |i| Ok(compare_utf16_strings(&entries[i].name, &entry.name)),
            )? != Some(index)
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
