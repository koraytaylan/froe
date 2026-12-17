//! What the map records promise, proven against hand-built segment
//! bytes: lookup, enumeration, work budgets, diff overlays, and the
//! hash arithmetic at the levels where masking must be exact.

use super::{
    map_entries, map_entries_with_limits, map_entry, map_size, map_size_with_maximum_work,
};
use crate::content::provider::tests::{CountingSegmentProvider, MemorySegmentProvider};
use crate::hashing::map_entry_hash;
use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
use crate::segment::record::RecordIdentifier;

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

/// Builds a leaf record for entries of (name, key record, value record),
/// sorting by unsigned hash then name in UTF-16 order as the writer
/// does.
fn leaf_record(level: u32, entries: &[(&str, u32, u32)]) -> Vec<u8> {
    let mut sorted: Vec<&(&str, u32, u32)> = entries.iter().collect();
    sorted.sort_by(|first, second| {
        map_entry_hash(first.0)
            .cmp(&map_entry_hash(second.0))
            .then_with(|| first.0.encode_utf16().cmp(second.0.encode_utf16()))
    });
    let head = (level << 29) | entries.len() as u32;
    let mut bytes = head.to_be_bytes().to_vec();
    for (name, _, _) in &sorted {
        bytes.extend_from_slice(&map_entry_hash(name).to_be_bytes());
    }
    for (_, key_record, value_record) in &sorted {
        bytes.extend_from_slice(&identifier_bytes(*key_record));
        bytes.extend_from_slice(&identifier_bytes(*value_record));
    }
    bytes
}

#[test]
fn empty_map_has_no_entries() {
    let segment = data_segment_identifier(1);
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(&[], &[(0, 0, leaf_record(0, &[]))]),
    );
    let map = RecordIdentifier::new(segment, 0);
    assert_eq!(map_size(&provider, map).expect("size"), 0);
    assert_eq!(map_entry(&provider, map, "anything").expect("lookup"), None);
    assert_eq!(map_entries(&provider, map).expect("entries"), Vec::new());
}

#[test]
fn leaf_lookup_finds_entries_by_name() {
    let segment = data_segment_identifier(1);
    // Records 1-3: name strings; 4-6: value targets (small strings as
    // stand-ins for node records).
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("alpha")),
                (2, 4, small_string_record("beta")),
                (3, 4, small_string_record("gamma")),
                (4, 4, small_string_record("v1")),
                (5, 4, small_string_record("v2")),
                (6, 4, small_string_record("v3")),
                (
                    10,
                    0,
                    leaf_record(0, &[("alpha", 1, 4), ("beta", 2, 5), ("gamma", 3, 6)]),
                ),
            ],
        ),
    );
    let map = RecordIdentifier::new(segment, 10);
    assert_eq!(map_size(&provider, map).expect("size"), 3);
    assert_eq!(
        map_entry(&provider, map, "beta").expect("lookup"),
        Some(RecordIdentifier::new(segment, 5))
    );
    assert_eq!(map_entry(&provider, map, "delta").expect("lookup"), None);

    let entries = map_entries(&provider, map).expect("entries");
    assert_eq!(entries.len(), 3);
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert!(names.contains(&"alpha") && names.contains(&"beta") && names.contains(&"gamma"));
}

#[test]
fn ordinary_map_enumeration_uses_the_provider_string_surface() {
    let segment = data_segment_identifier(2);
    let mut inner = MemorySegmentProvider::default();
    inner.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("child")),
                (4, 4, small_string_record("value")),
                (10, 0, leaf_record(0, &[("child", 1, 4)])),
            ],
        ),
    );
    let provider = CountingSegmentProvider::new(&inner);

    assert_eq!(
        map_entries(&provider, RecordIdentifier::new(segment, 10)).expect("entries")[0].name,
        "child"
    );
    assert_eq!(provider.string_reads(), 1);
}

#[test]
fn bounded_map_size_charges_each_diff_record_before_following_it() {
    let segment = data_segment_identifier(3);
    let diff_record = |base_record_number: u32| {
        let mut bytes = u32::MAX.to_be_bytes().to_vec();
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(&identifier_bytes(1));
        bytes.extend_from_slice(&identifier_bytes(4));
        bytes.extend_from_slice(&identifier_bytes(base_record_number));
        bytes
    };
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("child")),
                (4, 4, small_string_record("value")),
                (10, 0, leaf_record(0, &[("child", 1, 4)])),
                (11, 0, diff_record(10)),
                (12, 0, diff_record(11)),
            ],
        ),
    );
    let map = RecordIdentifier::new(segment, 12);

    assert!(matches!(
        map_size_with_maximum_work(&provider, map, 2),
        Err(crate::Error::MapTraversalWorkBudgetExceeded {
            maximum_work_units: 2,
            attempted_work_units: 3,
        })
    ));
    assert_eq!(
        map_size_with_maximum_work(&provider, map, 3).expect("exact diff budget"),
        (1, 3)
    );
}

#[test]
fn bounded_map_enumeration_guards_entries_names_and_record_work() {
    let segment = data_segment_identifier(4);
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("child")),
                (4, 4, small_string_record("value")),
                (10, 0, leaf_record(0, &[("child", 1, 4)])),
            ],
        ),
    );
    let map = RecordIdentifier::new(segment, 10);

    assert!(matches!(
        map_entries_with_limits(&provider, map, 0, u64::MAX, u64::MAX),
        Err(crate::Error::MapEntryBudgetExceeded {
            maximum_entries: 0,
            attempted_entries: 1,
        })
    ));
    assert!(matches!(
        map_entries_with_limits(&provider, map, 1, 4, u64::MAX),
        Err(crate::Error::StringMaterializationBudgetExceeded {
            maximum_stored_bytes: 4,
            attempted_stored_bytes: 5,
            value_identifier,
        }) if value_identifier == RecordIdentifier::new(segment, 1)
    ));
    assert!(matches!(
        map_entries_with_limits(&provider, map, 1, 5, 1),
        Err(crate::Error::MapTraversalWorkBudgetExceeded {
            maximum_work_units: 1,
            attempted_work_units: 6,
        })
    ));
    assert!(matches!(
        map_entries_with_limits(&provider, map, 1, 5, 5),
        Err(crate::Error::MapTraversalWorkBudgetExceeded {
            maximum_work_units: 5,
            attempted_work_units: 6,
        })
    ));
    let (entries, name_bytes, map_records) = map_entries_with_limits(&provider, map, 1, 5, 6)
        .expect("one record visit and five stored name bytes fit exactly");
    assert_eq!(entries.len(), 1);
    assert_eq!((name_bytes, map_records), (5, 1));
}

#[test]
fn a_map_record_already_handled_in_the_same_enumeration_is_not_walked_again() {
    let segment = data_segment_identifier(8);
    let name = "child";
    let hash = map_entry_hash(name);
    let bucket_index = (hash >> 27) & 0x1F;
    let mut branch = 0x21u32.to_be_bytes().to_vec();
    branch.extend_from_slice(&(1u32 << bucket_index).to_be_bytes());
    branch.extend_from_slice(&identifier_bytes(10));

    let mut leaf_provider = MemorySegmentProvider::default();
    leaf_provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record(name)),
                (4, 4, small_string_record("value")),
                (10, 0, leaf_record(0, &[(name, 1, 4)])),
            ],
        ),
    );
    let leaf = RecordIdentifier::new(segment, 10);
    let (_, _, leaf_visits) = map_entries_with_limits(&leaf_provider, leaf, 1, u64::MAX, u64::MAX)
        .expect("leaf enumeration");
    assert_eq!(
        leaf_visits, 1,
        "a leaf is one map record; reading it to leave the diff chain \
         already yields its entries"
    );

    let mut branch_provider = MemorySegmentProvider::default();
    branch_provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record(name)),
                (4, 4, small_string_record("value")),
                (10, 0, leaf_record(1, &[(name, 1, 4)])),
                (20, 1, branch),
            ],
        ),
    );
    let branch_map = RecordIdentifier::new(segment, 20);
    let (entries, _, branch_visits) =
        map_entries_with_limits(&branch_provider, branch_map, 1, u64::MAX, u64::MAX)
            .expect("branch enumeration");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        branch_visits, 2,
        "a branch and its one leaf are two records; the branch already \
         read to leave the diff chain must not be walked again"
    );

    let mut diff = 0xFFFF_FFFFu32.to_be_bytes().to_vec();
    diff.extend_from_slice(&map_entry_hash("alpha").to_be_bytes());
    diff.extend_from_slice(&identifier_bytes(1));
    diff.extend_from_slice(&identifier_bytes(6));
    diff.extend_from_slice(&identifier_bytes(10));
    let mut diff_provider = MemorySegmentProvider::default();
    diff_provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("alpha")),
                (2, 4, small_string_record("beta")),
                (4, 4, small_string_record("old")),
                (5, 4, small_string_record("kept")),
                (6, 4, small_string_record("new")),
                (10, 0, leaf_record(0, &[("alpha", 1, 4), ("beta", 2, 5)])),
                (20, 1, diff),
            ],
        ),
    );
    let (_, _, diff_visits) = map_entries_with_limits(
        &diff_provider,
        RecordIdentifier::new(segment, 20),
        2,
        u64::MAX,
        u64::MAX,
    )
    .expect("diff enumeration");
    assert_eq!(
        diff_visits, 2,
        "a diff and its base leaf are two records; the base already \
         identified as the trie root must not be walked again"
    );
}

#[test]
fn canonical_map_visit_requires_correct_bucket_hash_and_strict_collision_order() {
    let segment = data_segment_identifier(1);
    let bucket = map_entry_hash("Aa") >> 27;
    let make_branch = |bucket: u32, leaf| {
        let mut branch = 33u32.to_be_bytes().to_vec();
        branch.extend_from_slice(&(1u32 << bucket).to_be_bytes());
        branch.extend_from_slice(&identifier_bytes(leaf));
        branch
    };
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("Aa")),
                (2, 4, small_string_record("BB")),
                (3, 4, small_string_record("child")),
                (10, 0, leaf_record(1, &[("Aa", 1, 5), ("BB", 2, 6)])),
                (11, 0, leaf_record(1, &[("Aa", 1, 5), ("BB", 1, 6)])),
                (12, 0, leaf_record(1, &[("Aa", 2, 5), ("BB", 1, 6)])),
                (13, 0, leaf_record(1, &[("Aa", 3, 5)])),
                (20, 1, make_branch(bucket, 10)),
                (21, 1, make_branch(bucket ^ 1, 10)),
                (22, 1, make_branch(bucket, 11)),
                (23, 1, make_branch(bucket, 12)),
                (24, 1, make_branch(bucket, 13)),
            ],
        ),
    );
    let map = |number| RecordIdentifier::new(segment, number);
    let mut names = Vec::new();
    assert!(
        super::canonical::visit_entries(&provider, map(20), |name, value| {
            assert_eq!(map_entry(&provider, map(20), name)?, Some(value));
            names.push(name.to_owned());
            Ok(true)
        })
        .expect("valid branch")
    );
    assert_eq!(names, ["Aa", "BB"]);
    for record in 21..=24 {
        assert!(
            !super::canonical::visit_entries(&provider, map(record), |_, _| Ok(true))
                .expect("readable branch")
        );
    }
}

#[test]
fn colliding_hashes_resolve_by_name_within_a_leaf() {
    // "Aa", "BB", "AaAa", and "BBBB" all pairwise collide in Java's
    // string hash (and therefore in the scrambled map hash), driving
    // the binary-search-then-walk over equal hash runs.
    assert_eq!(map_entry_hash("Aa"), map_entry_hash("BB"));
    assert_eq!(map_entry_hash("AaAa"), map_entry_hash("BBBB"));
    let segment = data_segment_identifier(1);
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("Aa")),
                (2, 4, small_string_record("BB")),
                (3, 4, small_string_record("AaAa")),
                (4, 4, small_string_record("BBBB")),
                (5, 4, small_string_record("v1")),
                (6, 4, small_string_record("v2")),
                (7, 4, small_string_record("v3")),
                (8, 4, small_string_record("v4")),
                (
                    10,
                    0,
                    leaf_record(
                        0,
                        &[("Aa", 1, 5), ("BB", 2, 6), ("AaAa", 3, 7), ("BBBB", 4, 8)],
                    ),
                ),
            ],
        ),
    );
    let map = RecordIdentifier::new(segment, 10);
    assert_eq!(
        map_entry(&provider, map, "Aa").expect("lookup"),
        Some(RecordIdentifier::new(segment, 5))
    );
    assert_eq!(
        map_entry(&provider, map, "BB").expect("lookup"),
        Some(RecordIdentifier::new(segment, 6))
    );
    assert_eq!(
        map_entry(&provider, map, "AaAa").expect("lookup"),
        Some(RecordIdentifier::new(segment, 7))
    );
    assert_eq!(
        map_entry(&provider, map, "BBBB").expect("lookup"),
        Some(RecordIdentifier::new(segment, 8))
    );
    // "AaBB" shares the four-character collision hash but is absent:
    // the equal-hash walk must confirm names, not stop at the hash.
    assert_eq!(map_entry_hash("AaBB"), map_entry_hash("AaAa"));
    assert_eq!(map_entry(&provider, map, "AaBB").expect("lookup"), None);
}

#[test]
fn level_six_branch_lookup_sign_extends_the_masked_shift() {
    // At trie level 6 the shift distance is (32 - 7*5) & 31 = 29 with
    // an *arithmetic* shift. map_entry_hash("root") = 0xC28924EE has
    // its top bit set, so sign extension selects bucket
    // ((0xC28924EE as i32) >> 29) & 0x1F = 30 — a logical shift would
    // select bucket 6 and the lookup would miss.
    let name = "root";
    assert_eq!(map_entry_hash(name), 0xC289_24EE);
    let bucket_index = 30u32;
    let bitmap = 1u32 << bucket_index;

    // Head: level 6, declared size 33.
    let mut branch = ((6u32 << 29) | 0x21).to_be_bytes().to_vec();
    branch.extend_from_slice(&bitmap.to_be_bytes());
    branch.extend_from_slice(&identifier_bytes(10));

    let segment = data_segment_identifier(1);
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record(name)),
                (4, 4, small_string_record("value")),
                (10, 0, leaf_record(7, &[(name, 1, 4)])),
                (20, 1, branch),
            ],
        ),
    );
    let map = RecordIdentifier::new(segment, 20);
    assert_eq!(
        map_entry(&provider, map, name).expect("lookup"),
        Some(RecordIdentifier::new(segment, 4))
    );
}

#[test]
fn branch_lookup_descends_by_hash_bits() {
    let segment = data_segment_identifier(1);
    // Build a branch at level 0 with 33 declared entries (so it counts
    // as a branch) and one real leaf bucket containing "child".
    let name = "child";
    let hash = map_entry_hash(name);
    let bucket_index = (hash >> 27) & 0x1F;
    let bitmap = 1u32 << bucket_index;

    // Head: level 0, declared size 33 (0x21).
    let mut branch = 0x21u32.to_be_bytes().to_vec();
    branch.extend_from_slice(&bitmap.to_be_bytes());
    branch.extend_from_slice(&identifier_bytes(10));

    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record(name)),
                (4, 4, small_string_record("value")),
                (10, 0, leaf_record(1, &[(name, 1, 4)])),
                (20, 1, branch),
            ],
        ),
    );
    let map = RecordIdentifier::new(segment, 20);
    assert_eq!(
        map_entry(&provider, map, name).expect("lookup"),
        Some(RecordIdentifier::new(segment, 4))
    );
    // A name whose bucket bit is clear resolves to nothing.
    let mut absent_name = None;
    for candidate_index in 0..1000 {
        let candidate = format!("absent-{candidate_index}");
        let candidate_bucket = (map_entry_hash(&candidate) >> 27) & 0x1F;
        if candidate_bucket != bucket_index {
            absent_name = Some(candidate);
            break;
        }
    }
    let absent_name = absent_name.expect("some candidate lands in another bucket");
    assert_eq!(
        map_entry(&provider, map, &absent_name).expect("lookup"),
        None
    );

    let entries = map_entries(&provider, map).expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, name);
}

#[test]
fn a_resumed_walk_applies_the_first_diff_by_record_and_rejects_a_repeated_bucket() {
    let segment = data_segment_identifier(1);
    let mut branch = 33_u32.to_be_bytes().to_vec();
    branch.extend_from_slice(&0b1011_u32.to_be_bytes());
    for bucket in [10, 11, 10] {
        branch.extend_from_slice(&identifier_bytes(bucket));
    }
    let diff = |value, base| {
        let mut record = u32::MAX.to_be_bytes().to_vec();
        record.extend_from_slice(&map_entry_hash("same").to_be_bytes());
        for slot in [2, value, base] {
            record.extend_from_slice(&identifier_bytes(slot));
        }
        record
    };
    let mut inner = MemorySegmentProvider::default();
    inner.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("same")),
                (2, 4, small_string_record("same")),
                (10, 0, leaf_record(1, &[("same", 1, 4)])),
                (11, 0, leaf_record(1, &[("same", 2, 5)])),
                (20, 1, branch),
                (21, 1, diff(6, 20)),
                (22, 1, diff(7, 21)),
            ],
        ),
    );
    let provider = CountingSegmentProvider::new(&inner);
    let mut cursor = super::MapEntries::new(&provider, RecordIdentifier::new(segment, 22))
        .expect("diff chain and root");
    assert_eq!(provider.segment_reads_for(segment), 3);
    for (expected, reads) in [(4, 4), (7, 5)] {
        let entry = cursor.next_entry().expect("read leaf").expect("entry");
        assert_eq!(entry.value.record_number, expected);
        assert_eq!(provider.segment_reads_for(segment), reads);
    }
    assert!(matches!(
        cursor.next_entry(),
        Err(crate::Error::InvalidFormat { .. })
    ));
    assert_eq!(provider.segment_reads_for(segment), 5);
    assert_eq!(provider.string_reads(), 2);
}

#[test]
fn diff_overlays_one_entry_on_the_base_map() {
    let segment = data_segment_identifier(1);
    let mut provider = MemorySegmentProvider::default();

    // Base leaf (record 10): alpha -> 4, beta -> 5.
    // Diff (record 20): alpha -> 6 overlaid on record 10.
    let mut diff = 0xFFFF_FFFFu32.to_be_bytes().to_vec();
    diff.extend_from_slice(&map_entry_hash("alpha").to_be_bytes());
    diff.extend_from_slice(&identifier_bytes(1));
    diff.extend_from_slice(&identifier_bytes(6));
    diff.extend_from_slice(&identifier_bytes(10));

    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("alpha")),
                (2, 4, small_string_record("beta")),
                (4, 4, small_string_record("old")),
                (5, 4, small_string_record("kept")),
                (6, 4, small_string_record("new")),
                (10, 0, leaf_record(0, &[("alpha", 1, 4), ("beta", 2, 5)])),
                (20, 1, diff),
            ],
        ),
    );
    let map = RecordIdentifier::new(segment, 20);
    assert_eq!(
        map_size(&provider, map).expect("size"),
        2,
        "diff reports base size"
    );
    assert_eq!(
        map_entry(&provider, map, "alpha").expect("lookup"),
        Some(RecordIdentifier::new(segment, 6)),
        "diff overlays the changed entry"
    );
    assert_eq!(
        map_entry(&provider, map, "beta").expect("lookup"),
        Some(RecordIdentifier::new(segment, 5)),
        "other entries come from the base"
    );

    let entries = map_entries(&provider, map).expect("entries");
    let alpha = entries
        .iter()
        .find(|entry| entry.name == "alpha")
        .expect("alpha");
    assert_eq!(alpha.value, RecordIdentifier::new(segment, 6));
}

#[test]
fn cyclic_diff_chains_are_rejected_instead_of_hanging() {
    // A corrupt diff record whose base points back at itself.
    let segment = data_segment_identifier(1);
    let mut cyclic_diff = 0xFFFF_FFFFu32.to_be_bytes().to_vec();
    cyclic_diff.extend_from_slice(&map_entry_hash("x").to_be_bytes());
    cyclic_diff.extend_from_slice(&identifier_bytes(1));
    cyclic_diff.extend_from_slice(&identifier_bytes(1));
    cyclic_diff.extend_from_slice(&identifier_bytes(20)); // its own record
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[(1, 4, small_string_record("x")), (20, 1, cyclic_diff)],
        ),
    );
    let map = RecordIdentifier::new(segment, 20);
    assert!(map_size(&provider, map).is_err());
    assert!(map_entry(&provider, map, "y").is_err());
    assert!(map_entries(&provider, map).is_err());
}

#[test]
fn level_six_shift_masks_to_five_bits() {
    // At level 6 the Java shift distance is 32 - 35 = -3, masked to 29.
    // Verify our branch head helper agrees a level-6 record can branch
    // and the lookup math cannot panic for any hash.
    assert!(super::is_branch_head((6u32 << 29) | 0x64));
    assert!(
        !super::is_branch_head((7u32 << 29) | 0x64),
        "level 7 is always a leaf"
    );
    let shift = (32i32 - (6i32 + 1) * 5) & 31;
    assert_eq!(shift, 29);
}

/// `MapRecord.compare` merges both leaves in hash order, interleaving
/// deletions, changes and additions, and reports a diff record's own entry
/// after its base's changes.
#[test]
fn comparison_follows_hash_order_and_reports_a_diff_entry_last() {
    use super::compare::{MapChange, compare_maps};
    let segment = data_segment_identifier(1);
    let at = |record| RecordIdentifier::new(segment, record);
    let mut diff = 0xFFFF_FFFFu32.to_be_bytes().to_vec();
    diff.extend_from_slice(&map_entry_hash("alpha").to_be_bytes());
    diff.extend_from_slice(&identifier_bytes(1));
    diff.extend_from_slice(&identifier_bytes(6));
    diff.extend_from_slice(&identifier_bytes(10));
    let mut provider = MemorySegmentProvider::default();
    provider.insert(
        segment,
        synthetic_data_segment(
            &[],
            &[
                (1, 4, small_string_record("alpha")),
                (2, 4, small_string_record("beta")),
                (3, 4, small_string_record("gamma")),
                (4, 4, small_string_record("v4")),
                (5, 4, small_string_record("v5")),
                (6, 4, small_string_record("v6")),
                (7, 4, small_string_record("delta")),
                (8, 4, small_string_record("v8")),
                (9, 4, small_string_record("v9")),
                (10, 0, leaf_record(0, &[("alpha", 1, 4), ("beta", 2, 5)])),
                (
                    11,
                    0,
                    leaf_record(0, &[("alpha", 1, 4), ("beta", 2, 5), ("gamma", 3, 6)]),
                ),
                (
                    12,
                    0,
                    leaf_record(0, &[("beta", 2, 9), ("gamma", 3, 6), ("delta", 7, 8)]),
                ),
                (13, 0, leaf_record(0, &[("alpha", 1, 4), ("beta", 2, 9)])),
                (20, 1, diff),
            ],
        ),
    );
    let change = |name: &str, before: Option<u32>, after: Option<u32>| MapChange {
        name: name.to_owned(),
        before: before.map(at),
        after: after.map(at),
    };
    let mut expected = vec![
        change("alpha", Some(4), None),
        change("beta", Some(5), Some(9)),
        change("delta", None, Some(8)),
    ];
    expected.sort_by_key(|change| map_entry_hash(&change.name));
    assert_eq!(
        compare_maps(&provider, at(11), at(12)).expect("compare"),
        expected
    );
    assert_eq!(
        compare_maps(&provider, at(10), at(20)).expect("compare"),
        [change("alpha", Some(4), Some(6))]
    );
    // The base differs from `before` in beta; the diff's alpha comes last.
    assert_eq!(
        compare_maps(&provider, at(13), at(20)).expect("compare"),
        [
            change("beta", Some(9), Some(5)),
            change("alpha", Some(4), Some(6))
        ]
    );
    assert_eq!(
        compare_maps(&provider, at(20), at(13)).expect("compare"),
        [
            change("beta", Some(5), Some(9)),
            change("alpha", Some(6), Some(4))
        ]
    );
}

/// `MapRecord.getEntry`'s probes over in-memory `(hash, key)` entries.
fn search(entries: &[(u32, &str)], level: u32, hash: u32, key: &str) -> Option<usize> {
    super::interpolation_search(
        entries.len(),
        level,
        hash,
        |position| Ok(entries[position].0),
        |position| Ok(entries[position].1.cmp(key)),
    )
    .unwrap()
}

#[test]
fn the_interpolation_search_finds_the_entry_its_probe_lands_on_among_namesakes() {
    // Two entries of one hash and key: the probe interpolates over the
    // whole hash range, so a small hash lands on the first, the largest
    // on the last — whichever `MapEntry.compareTo` put there.
    assert_eq!(search(&[(5, "a"), (5, "a")], 0, 5, "a"), Some(0));
    assert_eq!(
        search(&[(u32::MAX, "a"), (u32::MAX, "a")], 0, u32::MAX, "a"),
        Some(1)
    );
    // Narrowing past a smaller hash lands on the first namesake after it.
    assert_eq!(
        search(&[(1, "x"), (5, "a"), (5, "a"), (9, "y")], 0, 5, "a"),
        Some(1)
    );
}

#[test]
fn the_interpolation_search_compares_keys_of_one_hash_in_order() {
    let entries = [(1, "x"), (5, "a"), (5, "b"), (5, "c"), (9, "y")];
    for (position, key) in [(1, "a"), (2, "b"), (3, "c")] {
        assert_eq!(search(&entries, 0, 5, key), Some(position), "{key}");
    }
    assert_eq!(search(&entries, 0, 5, "d"), None);
    assert_eq!(search(&entries, 0, 6, "a"), None);
    // A deeper leaf's range is its bucket's: level 1 keeps the top five bits.
    let bucket = 3u32 << 27;
    let deep = [(bucket | 2, "a"), (bucket | 7, "b")];
    assert_eq!(search(&deep, 1, bucket | 7, "b"), Some(1));
}

#[test]
fn no_leaf_makes_the_interpolation_divide_by_zero() {
    // `MapRecord.getEntry` divides by `qH - pH`; every leaf of up to four
    // entries over boundary and colliding hashes, any keys in any order
    // (sorted or not, as no writer produces), searched at the levels
    // whose bounds differ most, finishes without Java's
    // `ArithmeticException` — the invariant `interpolation_search`
    // documents.
    let hashes = [0u32, 5, 6, u32::MAX];
    let keys = ["a", "b", "c"];
    let choices = hashes.len() * keys.len();
    for size in 1..=4u32 {
        for combination in 0..choices.pow(size) {
            let mut rest = combination;
            let entries: Vec<(u32, &str)> = (0..size)
                .map(|_| {
                    let pick = rest % choices;
                    rest /= choices;
                    (hashes[pick % hashes.len()], keys[pick / hashes.len()])
                })
                .collect();
            for level in [0, 1, 7] {
                for hash in hashes {
                    for key in ["a", "b", "c", "d"] {
                        if let Err(error) = super::interpolation_search(
                            entries.len(),
                            level,
                            hash,
                            |position| Ok(entries[position].0),
                            |position| Ok(entries[position].1.cmp(key)),
                        ) {
                            panic!("{entries:?} at level {level}, {hash} {key}: {error}");
                        }
                    }
                }
            }
        }
    }
}
