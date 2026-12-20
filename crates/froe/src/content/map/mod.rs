//! Map records: the hash array mapped trie storing child nodes by name.
//!
//! A map stores `name → record identifier` entries. Three physical shapes
//! exist, discriminated by the 32-bit head word:
//!
//! * a *diff* (`head == 0xFFFFFFFF`) overlays one changed entry on a base
//!   map — written when a single entry of a large map was updated;
//! * a *branch* (more than 32 entries, level below 7) holds a bitmap of 32
//!   buckets selected by five bits of the entry name's hash, each bucket
//!   pointing at a sub-map one level deeper;
//! * a *leaf* holds the entries directly: a sorted array of hashes
//!   followed by interleaved key and value record identifiers.
//!
//! The hash is `(utf16_string_hash(name) ^ M) * M + A` with Java's wrapping
//! 32-bit arithmetic, and hashes compare as *unsigned* values in leaf
//! ordering. Branch bucket selection at level 6 relies on Java masking
//! shift distances to five bits — the shift becomes `29`, re-reading the
//! hash's top bits. Both quirks are load-bearing and reproduced here.

pub(crate) mod canonical;
pub(crate) mod compare;
pub(crate) mod raw;

use crate::content::provider::SegmentProvider;
use crate::content::value::{read_string, read_string_stored_length};
use crate::error::{Error, Result};
use crate::hashing::map_entry_hash;
use crate::segment::record::RecordIdentifier;
use crate::segment::view::SegmentView;

/// The head word marking a diff record.
const DIFF_HEAD: u32 = 0xFFFF_FFFF;

/// Mask extracting the entry count from a head word (29 bits).
const SIZE_MASK: u32 = 0x1FFF_FFFF;

/// Shift extracting the trie level from a head word (3 bits).
const LEVEL_SHIFT: u32 = 29;

/// Entries per branch level.
const BUCKETS_PER_LEVEL: u32 = 32;

/// Levels below this may be branches; level 7 records are always leaves.
const MAXIMUM_LEVEL: u32 = 7;

/// Upper bound on the number of map records visited while descending one
/// lookup or diff chain. Valid data never comes close (at most seven trie
/// levels plus a single diff); corrupt data could otherwise form a cycle
/// of records and hang the reader.
const MAXIMUM_WALK_LENGTH: u32 = 1024;

/// The error returned when a map walk exceeds [`MAXIMUM_WALK_LENGTH`].
fn walk_too_long(map_identifier: RecordIdentifier) -> Error {
    Error::InvalidFormat {
        details: format!(
            "map walk starting at {map_identifier} exceeds {MAXIMUM_WALK_LENGTH} records; \
             the map records probably form a cycle"
        ),
    }
}

/// One entry of a map: the child name and the record it points to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MapEntry {
    /// The entry's key — for child node maps, the child's name.
    pub name: String,
    /// The record the entry points to — for child node maps, the child's
    /// node record.
    pub value: RecordIdentifier,
}

/// The number of entries in the map rooted at `map_identifier`.
/// A diff record reports the size of its base map.
pub fn map_size(provider: &dyn SegmentProvider, map_identifier: RecordIdentifier) -> Result<u64> {
    let mut current = map_identifier;
    for _ in 0..MAXIMUM_WALK_LENGTH {
        let view = provider.segment(current.segment)?;
        let head = view.read_u32(current.record_number, 0)?;
        if head == DIFF_HEAD {
            current = view.read_record_identifier(current.record_number, 8, 2)?;
            continue;
        }
        return Ok(u64::from(head & SIZE_MASK));
    }
    Err(walk_too_long(map_identifier))
}

/// Reads a map's declared size while bounding record visits through a corrupt
/// diff chain. Returns the size and records inspected.
pub(crate) fn map_size_with_maximum_work(
    provider: &dyn SegmentProvider,
    map_identifier: RecordIdentifier,
    maximum_work_units: u64,
) -> Result<(u64, u64)> {
    let mut current = map_identifier;
    for visited_map_records in 1..=u64::from(MAXIMUM_WALK_LENGTH) {
        if visited_map_records > maximum_work_units {
            return Err(Error::MapTraversalWorkBudgetExceeded {
                maximum_work_units,
                attempted_work_units: visited_map_records,
            });
        }
        let view = provider.segment(current.segment)?;
        let head = view.read_u32(current.record_number, 0)?;
        if head == DIFF_HEAD {
            current = view.read_record_identifier(current.record_number, 8, 2)?;
            continue;
        }
        return Ok((u64::from(head & SIZE_MASK), visited_map_records));
    }
    Err(walk_too_long(map_identifier))
}

/// Looks up the entry named `name`, returning the record identifier it
/// maps to, or `None` when the map has no such entry.
///
/// A Java-only tree name (`crate::java_name`) finds the entry froe wrote
/// for it: its stored key under the hash of its Java string — an entry no
/// Java lookup finds, which only froe's own bookkeeping names.
pub fn map_entry(
    provider: &dyn SegmentProvider,
    map_identifier: RecordIdentifier,
    name: &str,
) -> Result<Option<RecordIdentifier>> {
    Ok(map_entry_records(provider, map_identifier, name)?.map(|entry| entry.value))
}

/// A successful lookup also identifies the stored key. Oak's writer must
/// reuse that exact record when overlaying a diff or rewriting a bucket.
pub(crate) struct EntryRecords {
    pub(crate) key: RecordIdentifier,
    pub(crate) value: RecordIdentifier,
}

pub(crate) fn map_entry_records(
    provider: &dyn SegmentProvider,
    map_identifier: RecordIdentifier,
    name: &str,
) -> Result<Option<EntryRecords>> {
    let hash = map_entry_hash(name);
    let name = &*crate::java_name::stored_form(name);
    let mut current = map_identifier;
    for _ in 0..MAXIMUM_WALK_LENGTH {
        let view = provider.segment(current.segment)?;
        let head = view.read_u32(current.record_number, 0)?;

        if head == DIFF_HEAD {
            // Diff: one overlaid entry (hash, key, value), then the base.
            let stored_hash = view.read_u32(current.record_number, 4)?;
            if stored_hash == hash {
                let key_identifier = view.read_record_identifier(current.record_number, 8, 0)?;
                if &*provider.string(key_identifier)? == name {
                    return Ok(Some(EntryRecords {
                        key: key_identifier,
                        value: view.read_record_identifier(current.record_number, 8, 1)?,
                    }));
                }
            }
            current = view.read_record_identifier(current.record_number, 8, 2)?;
            continue;
        }

        let size = head & SIZE_MASK;
        let level = head >> LEVEL_SHIFT;
        if size == 0 {
            return Ok(None);
        }
        if size > BUCKETS_PER_LEVEL && level < MAXIMUM_LEVEL {
            // Branch: five hash bits select one of 32 buckets.
            let bitmap = view.read_u32(current.record_number, 4)?;
            // Java computes `hash >> (32 - (level + 1) * 5)` with the shift
            // distance masked to five bits; at level 6 the distance is -3,
            // which masks to 29. The shift is arithmetic on the signed hash.
            let shift = (32i32 - (level as i32 + 1) * 5) & 31;
            let bucket_index = (((hash as i32) >> shift) & 0x1F) as u32;
            let bit = 1u32 << bucket_index;
            if bitmap & bit == 0 {
                return Ok(None);
            }
            let bucket_position = (bitmap & (bit - 1)).count_ones() as usize;
            current = view.read_record_identifier(current.record_number, 8, bucket_position)?;
            continue;
        }

        // Leaf: hashes sorted as unsigned values, then interleaved
        // (key, value) identifier pairs.
        return leaf_entry(provider, &view, current, size, level, hash, name);
    }
    Err(walk_too_long(map_identifier))
}

/// The shape of a stored map record, its entries as `(name, stored hash,
/// value)` in storage order: what Oak's segment writer starts from when it
/// updates the map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MapLayout {
    /// A leaf at `level`.
    Leaf {
        level: u32,
        entries: Vec<(String, u32, RecordIdentifier)>,
    },
    /// A branch at `level`: its 32 buckets, absent ones `None`.
    Branch {
        level: u32,
        buckets: Vec<Option<MapLayout>>,
    },
    /// A diff: one entry overlaid on its base.
    Diff {
        entry: (String, u32, RecordIdentifier),
        base: Box<MapLayout>,
    },
}

/// Reads the shape of the map record `map_identifier`.
pub(crate) fn map_layout(
    provider: &dyn SegmentProvider,
    map_identifier: RecordIdentifier,
) -> Result<MapLayout> {
    let mut visited = std::collections::HashSet::new();
    layout_at(provider, map_identifier, 0, &mut visited)
}

/// Validates a leaf record's declared entry count against segment size and
/// verifies all `4 + size * 16` record bytes exist before allocating.
pub(super) fn validated_leaf_size(
    view: &crate::segment::view::SegmentView<'_>,
    record_number: u32,
    size: u32,
) -> Result<(usize, usize)> {
    let size = size as usize;
    let maximum_entries = crate::segment::parsed_segment::MAXIMUM_SEGMENT_SIZE / 16;
    if size > maximum_entries {
        return Err(Error::InvalidFormat {
            details: format!(
                "map leaf record {record_number} in segment {} declares {size} entries, \
                 exceeding the {maximum_entries}-entry segment limit",
                view.structure.identifier
            ),
        });
    }
    let identifiers_base = 4 + size * 4;
    let required_bytes = 4 + size * 16;
    view.read_bytes(record_number, 0, required_bytes)?;
    Ok((size, identifiers_base))
}

fn layout_at(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    depth: u32,
    visited: &mut std::collections::HashSet<RecordIdentifier>,
) -> Result<MapLayout> {
    if depth > MAXIMUM_LEVEL + 1 {
        return Err(walk_too_long(identifier));
    }
    if !visited.insert(identifier) {
        return Err(walk_too_long(identifier));
    }
    let view = provider.segment(identifier.segment)?;
    let number = identifier.record_number;
    let head = view.read_u32(number, 0)?;
    if head == DIFF_HEAD {
        let hash = view.read_u32(number, 4)?;
        let key = view.read_record_identifier(number, 8, 0)?;
        let value = view.read_record_identifier(number, 8, 1)?;
        let base = view.read_record_identifier(number, 8, 2)?;
        return Ok(MapLayout::Diff {
            entry: (provider.string(key)?.as_ref().to_owned(), hash, value),
            base: Box::new(layout_at(provider, base, depth + 1, visited)?),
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
                continue;
            }
            let bucket = view.read_record_identifier(number, 8, position)?;
            position += 1;
            buckets.push(Some(layout_at(provider, bucket, depth + 1, visited)?));
        }
        return Ok(MapLayout::Branch { level, buckets });
    }
    let (size, identifiers_base) = validated_leaf_size(&view, number, size)?;
    let mut entries = Vec::with_capacity(size);
    for position in 0..size {
        let hash = view.read_u32(number, 4 + position * 4)?;
        let key = view.read_record_identifier(number, identifiers_base, position * 2)?;
        let value = view.read_record_identifier(number, identifiers_base, position * 2 + 1)?;
        entries.push((provider.string(key)?.as_ref().to_owned(), hash, value));
    }
    Ok(MapLayout::Leaf { level, entries })
}

/// `MapRecord.getEntry` in a leaf: Oak's interpolation search over the
/// sorted hash array, comparing key strings where a probe meets the
/// hash. Where two entries share one hash and one key — a name only Java
/// held, rehashed beside its namesake (`crate::java_name`) — the one the
/// interpolation lands on is found, as in Oak.
fn leaf_entry(
    provider: &dyn SegmentProvider,
    view: &crate::segment::view::SegmentView<'_>,
    leaf: RecordIdentifier,
    size: u32,
    level: u32,
    hash: u32,
    name: &str,
) -> Result<Option<EntryRecords>> {
    let (size, identifiers_base) = validated_leaf_size(view, leaf.record_number, size)?;
    let found = interpolation_search(
        size,
        level,
        hash,
        |position| view.read_u32(leaf.record_number, 4 + position * 4),
        |position| {
            let key_identifier =
                view.read_record_identifier(leaf.record_number, identifiers_base, position * 2)?;
            Ok(crate::hashing::compare_utf16_strings(
                &provider.string(key_identifier)?,
                name,
            ))
        },
    )?;
    match found {
        Some(position) => Ok(Some(EntryRecords {
            key: view.read_record_identifier(leaf.record_number, identifiers_base, position * 2)?,
            value: view.read_record_identifier(
                leaf.record_number,
                identifiers_base,
                position * 2 + 1,
            )?,
        })),
        None => Ok(None),
    }
}

/// The interpolation search of `MapRecord.getEntry` over a leaf of `size`
/// entries at `level`: `hash_at` reads a stored hash, `compare_key`
/// compares a stored key with the name sought (`String.compareTo`).
///
/// Oak's probe divides by `qH - pH` (`ldiv`), which would throw
/// `ArithmeticException` at zero; that division is reproduced, and so is
/// the exception. No leaf reaches it, whatever its hashes and keys: the
/// bounds keep `pH <= h <= qH` (a probe below `h`, or at `h` with a smaller
/// key, raises `pH`; one above, or at `h` with a larger key, lowers `qH`),
/// so a zero divisor needs both at `h`. Once `pH` is `h` the next probe is
/// at `p`, and moving `qH` there ends the loop (`q = p - 1`); once `qH` is
/// `h` the next is at `q`, and moving `pH` there ends it (`p = q + 1`).
/// The initial bounds differ at every level (`~mask` is never zero).
pub(crate) fn interpolation_search(
    size: usize,
    level: u32,
    hash: u32,
    mut hash_at: impl FnMut(usize) -> Result<u32>,
    mut compare_key: impl FnMut(usize) -> Result<std::cmp::Ordering>,
) -> Result<Option<usize>> {
    #[expect(clippy::cast_possible_wrap, reason = "Java's int arithmetic")]
    let shift = (32i32 - level as i32 * 5) & 63;
    #[expect(clippy::cast_sign_loss, reason = "masked to six bits")]
    let mask = (-1i64).wrapping_shl(shift as u32);
    let target = i64::from(hash);
    #[expect(clippy::cast_possible_wrap, reason = "a leaf holds at most 32 entries")]
    let (mut p, mut q) = (0i64, size as i64 - 1);
    let mut low_hash = target & mask;
    let mut high_hash = low_hash | !mask;
    while p <= q {
        let Some(i) = ((q - p) * (target - low_hash))
            .checked_div(high_hash - low_hash)
            .map(|step| p + step)
        else {
            return Err(Error::InvalidFormat {
                details: "java.lang.ArithmeticException: / by zero (MapRecord.getEntry)".to_owned(),
            });
        };
        #[expect(clippy::cast_sign_loss, reason = "p <= i <= q")]
        let index = i as usize;
        let probed = i64::from(hash_at(index)?);
        let mut order = probed.cmp(&target);
        if order == std::cmp::Ordering::Equal {
            order = compare_key(index)?;
            if order == std::cmp::Ordering::Equal {
                return Ok(Some(index));
            }
        }
        if order == std::cmp::Ordering::Less {
            p = i + 1;
            low_hash = probed;
        } else {
            q = i - 1;
            high_hash = probed;
        }
    }
    Ok(None)
}

/// Reads all entries of the map rooted at `map_identifier`, in storage
/// order (leaf order within each bucket, buckets in ascending bit order).
///
/// A diff overlays its entry on the base map by *key record identifier*
/// equality, matching the Java reader.
pub fn map_entries(
    provider: &dyn SegmentProvider,
    map_identifier: RecordIdentifier,
) -> Result<Vec<MapEntry>> {
    map_entries_internal(provider, map_identifier, None).map(|(entries, _, _)| entries)
}

/// Reads all map entries while bounding concrete entries, cumulative stored
/// key bytes, and map-record/key-byte work before allocation or materialization.
///
/// The returned counters are, respectively, the stored key bytes
/// materialized and map records visited. Work is their sum.
pub fn map_entries_with_limits(
    provider: &dyn SegmentProvider,
    map_identifier: RecordIdentifier,
    maximum_entries: u64,
    maximum_stored_name_bytes: u64,
    maximum_work_units: u64,
) -> Result<(Vec<MapEntry>, u64, u64)> {
    map_entries_internal(
        provider,
        map_identifier,
        Some(MapEnumerationBudget {
            maximum_entries,
            entries: 0,
            maximum_stored_name_bytes,
            maximum_work_units,
            stored_name_bytes: 0,
            visited_map_records: 0,
        }),
    )
}

fn map_entries_internal(
    provider: &dyn SegmentProvider,
    map_identifier: RecordIdentifier,
    budget: Option<MapEnumerationBudget>,
) -> Result<(Vec<MapEntry>, u64, u64)> {
    let mut cursor = MapEntries::open(provider, map_identifier, budget)?;
    let mut entries = Vec::new();
    while let Some(entry) = cursor.next_entry()? {
        entries.push(entry);
    }
    let (bytes, records) = cursor.budget.map_or((0, 0), |budget| {
        (budget.stored_name_bytes, budget.visited_map_records)
    });
    Ok((entries, bytes, records))
}

struct MapEnumerationBudget {
    entries: u64,
    maximum_entries: u64,
    maximum_stored_name_bytes: u64,
    maximum_work_units: u64,
    stored_name_bytes: u64,
    visited_map_records: u64,
}

fn charge_map_record(budget: &mut Option<MapEnumerationBudget>) -> Result<()> {
    let Some(budget) = budget else {
        return Ok(());
    };
    let attempted_map_records = budget.visited_map_records.saturating_add(1);
    let attempted_work_units = attempted_map_records.saturating_add(budget.stored_name_bytes);
    if attempted_work_units > budget.maximum_work_units {
        return Err(Error::MapTraversalWorkBudgetExceeded {
            maximum_work_units: budget.maximum_work_units,
            attempted_work_units,
        });
    }
    budget.visited_map_records = attempted_map_records;
    Ok(())
}

fn read_map_name(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    budget: &mut Option<MapEnumerationBudget>,
) -> Result<String> {
    let Some(budget) = budget else {
        return Ok(provider.string(identifier)?.as_ref().to_owned());
    };
    let stored_length = read_string_stored_length(provider, identifier)?;
    let attempted_stored_bytes = budget.stored_name_bytes.saturating_add(stored_length);
    if attempted_stored_bytes > budget.maximum_stored_name_bytes {
        return Err(Error::StringMaterializationBudgetExceeded {
            maximum_stored_bytes: budget.maximum_stored_name_bytes,
            attempted_stored_bytes,
            value_identifier: identifier,
        });
    }
    let attempted_work_units = budget
        .visited_map_records
        .saturating_add(attempted_stored_bytes);
    if attempted_work_units > budget.maximum_work_units {
        return Err(Error::MapTraversalWorkBudgetExceeded {
            maximum_work_units: budget.maximum_work_units,
            attempted_work_units,
        });
    }
    budget.stored_name_bytes = attempted_stored_bytes;
    read_string(provider, identifier)
}

/// Resume a leaf without rereading or recharging its segment. A level-seven
/// collision leaf can hold far more than 32 entries.
struct Leaf<'provider> {
    view: SegmentView<'provider>,
    number: u32,
    size: usize,
    next: usize,
}

/// The same storage-order walk serves full, budgeted and streaming reads.
/// Only reached records enter the corruption check. A key's hash fixes its
/// unique bucket path, so a second visit to any trie record is a cycle or
/// an invalid shared subtree.
pub(crate) struct MapEntries<'provider> {
    provider: &'provider dyn SegmentProvider,
    overlays: Vec<(RecordIdentifier, RecordIdentifier)>,
    visited: std::collections::HashSet<RecordIdentifier>,
    pending: Vec<RecordIdentifier>,
    leaf: Option<Leaf<'provider>>,
    budget: Option<MapEnumerationBudget>,
    remaining_declared: u64,
}

impl<'provider> MapEntries<'provider> {
    pub(crate) fn new(
        provider: &'provider dyn SegmentProvider,
        identifier: RecordIdentifier,
    ) -> Result<Self> {
        Self::open(provider, identifier, None)
    }

    fn open(
        provider: &'provider dyn SegmentProvider,
        identifier: RecordIdentifier,
        budget: Option<MapEnumerationBudget>,
    ) -> Result<Self> {
        let mut cursor = Self {
            provider,
            overlays: Vec::new(),
            visited: std::collections::HashSet::new(),
            pending: Vec::new(),
            leaf: None,
            budget,
            remaining_declared: 0,
        };
        let mut current = identifier;
        for _ in 0..MAXIMUM_WALK_LENGTH {
            charge_map_record(&mut cursor.budget)?;
            let view = provider.segment(current.segment)?;
            let number = current.record_number;
            let head = view.read_u32(number, 0)?;
            if head != DIFF_HEAD {
                cursor.remaining_declared = u64::from(head & SIZE_MASK);
                cursor.visited.insert(current);
                cursor.expand(view, number, head)?;
                return Ok(cursor);
            }
            // First matching key record wins, even across multiple diffs.
            let key = view.read_record_identifier(number, 8, 0)?;
            let value = view.read_record_identifier(number, 8, 1)?;
            if !cursor.overlays.iter().any(|(existing, _)| *existing == key) {
                cursor.overlays.push((key, value));
            }
            current = view.read_record_identifier(number, 8, 2)?;
        }
        Err(walk_too_long(identifier))
    }

    /// For pending-node accounting only. Never allocate or stop the walk
    /// based on a potentially corrupt count.
    pub(crate) fn remaining_declared(&self) -> u64 {
        self.remaining_declared
    }

    fn expand(&mut self, view: SegmentView<'provider>, number: u32, head: u32) -> Result<()> {
        if head == DIFF_HEAD {
            // A nested diff below a branch never occurs in well-formed
            // data. As before, follow its base without a root overlay.
            self.pending
                .push(view.read_record_identifier(number, 8, 2)?);
        } else if is_branch_head(head) {
            let count = view.read_u32(number, 4)?.count_ones() as usize;
            let start = self.pending.len();
            for position in 0..count {
                self.pending
                    .push(view.read_record_identifier(number, 8, position)?);
            }
            // Pop the lowest occupied bucket first.
            self.pending[start..].reverse();
        } else {
            self.leaf = Some(Leaf {
                view,
                number,
                size: (head & SIZE_MASK) as usize,
                next: 0,
            });
        }
        Ok(())
    }

    pub(crate) fn next_entry(&mut self) -> Result<Option<MapEntry>> {
        loop {
            if let Some(leaf) = &mut self.leaf
                && leaf.next < leaf.size
            {
                if let Some(budget) = &mut self.budget {
                    budget.entries = budget.entries.saturating_add(1);
                    if budget.entries > budget.maximum_entries {
                        return Err(Error::MapEntryBudgetExceeded {
                            maximum_entries: budget.maximum_entries,
                            attempted_entries: budget.entries,
                        });
                    }
                }
                let base = 4 + leaf.size * 4;
                let position = leaf.next * 2;
                let key = leaf
                    .view
                    .read_record_identifier(leaf.number, base, position)?;
                let value = leaf
                    .view
                    .read_record_identifier(leaf.number, base, position + 1)?;
                let name = read_map_name(self.provider, key, &mut self.budget)?;
                let value = self
                    .overlays
                    .iter()
                    .find(|(overlay, _)| *overlay == key)
                    .map_or(value, |(_, replacement)| *replacement);
                leaf.next += 1;
                self.remaining_declared = self.remaining_declared.saturating_sub(1);
                return Ok(Some(MapEntry { name, value }));
            }
            self.leaf = None;
            let Some(identifier) = self.pending.pop() else {
                return Ok(None);
            };
            if !self.visited.insert(identifier) {
                return Err(walk_too_long(identifier));
            }
            charge_map_record(&mut self.budget)?;
            let view = self.provider.segment(identifier.segment)?;
            let head = view.read_u32(identifier.record_number, 0)?;
            self.expand(view, identifier.record_number, head)?;
        }
    }
}

/// Validation helper shared by tests and diagnostics: `true` when the head
/// word describes a branch record.
#[must_use]
pub fn is_branch_head(head: u32) -> bool {
    head != DIFF_HEAD
        && (head & SIZE_MASK) > BUCKETS_PER_LEVEL
        && (head >> LEVEL_SHIFT) < MAXIMUM_LEVEL
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod hardening_tests {
    use super::map_layout;
    use crate::content::provider::tests::MemorySegmentProvider;
    use crate::error::Error;
    use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
    use crate::segment::record::RecordIdentifier;

    fn identifier_bytes(record_number: u32) -> [u8; 6] {
        let mut bytes = [0u8; 6];
        bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
        bytes
    }

    fn branch_record_all_pointing_to(level: u32, target: u32) -> Vec<u8> {
        let head = (level << 29) | 0x21;
        let mut bytes = head.to_be_bytes().to_vec();
        bytes.extend_from_slice(&u32::MAX.to_be_bytes());
        for _ in 0..32 {
            bytes.extend_from_slice(&identifier_bytes(target));
        }
        bytes
    }

    #[test]
    fn map_layout_rejects_oversized_leaf_head_without_oom() {
        let segment = data_segment_identifier(1);
        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(&[], &[(0, 0, 0xFFFF_FFFEu32.to_be_bytes().to_vec())]),
        );
        let err = map_layout(&provider, RecordIdentifier::new(segment, 0)).unwrap_err();
        assert!(matches!(err, Error::InvalidFormat { .. }), "got {err:?}");
    }

    #[test]
    fn map_layout_rejects_eight_level_branch_dag_promptly() {
        let segment = data_segment_identifier(2);
        let mut records = vec![(0u32, 0u8, (7u32 << 29).to_be_bytes().to_vec())];
        for level in 0..7u32 {
            let record_number = 7 - level;
            let target = record_number - 1;
            records.push((
                record_number,
                0,
                branch_record_all_pointing_to(level, target),
            ));
        }
        records.sort_by_key(|(record_number, _, _)| *record_number);
        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));
        let err = map_layout(&provider, RecordIdentifier::new(segment, 7)).unwrap_err();
        assert!(matches!(err, Error::InvalidFormat { .. }), "got {err:?}");
    }
}
