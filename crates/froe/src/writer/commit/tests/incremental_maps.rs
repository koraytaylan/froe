//! The commit path must not enumerate or rewrite unrelated child buckets.

use super::super::{ChildEdits, rewrite_node_with_child_edits};
use crate::content::map::raw::{self, RawMap};
use crate::content::map::{map_entries, map_entry};
use crate::content::node::NodeState;
use crate::content::provider::tests::CountingSegmentProvider;
use crate::segment::record::RecordIdentifier;
use crate::writer::record_writer::ChildNodesToWrite;
use crate::writer::record_writer::test_support::{MemoryStore, new_writer};

fn many_children(
    count: usize,
) -> (
    MemoryStore,
    RecordIdentifier,
    RecordIdentifier,
    RecordIdentifier,
) {
    let mut writer = new_writer();
    let original = writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
        .expect("original child");
    let replacement = writer
        .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
        .expect("replacement");
    let children = (0..count)
        .map(|index| (format!("child-{index:05}"), original))
        .collect();
    let parent = writer
        .write_node(None, &[], &ChildNodesToWrite::Many(children), &[])
        .expect("parent");
    (
        writer.finish().expect("base"),
        parent,
        original,
        replacement,
    )
}

fn child_map(store: &MemoryStore, parent: RecordIdentifier) -> RecordIdentifier {
    NodeState::new(store, parent)
        .child_map_identifier()
        .expect("child map")
}

fn sparse_edit(
    store: &mut MemoryStore,
    parent: RecordIdentifier,
    edits: &ChildEdits,
) -> RecordIdentifier {
    let provider = CountingSegmentProvider::new(store);
    let mut writer = new_writer();
    let rewritten = rewrite_node_with_child_edits(&provider, &mut writer, Some(parent), edits)
        .expect("rewrite");
    let written = writer.finish().expect("finish");
    let bytes: usize = written
        .segments
        .values()
        .map(|(_, bytes)| bytes.len())
        .sum();
    let reads = provider.string_reads();
    assert!(
        bytes <= 8192 && reads <= 256,
        "{bytes} bytes, {reads} key reads"
    );
    store.segments.extend(written.segments);
    rewritten
}

#[test]
fn sparse_edits_share_untouched_buckets_of_a_wide_map() {
    let (mut store, parent, original, replacement) = many_children(64_000);
    let base = child_map(&store, parent);
    let edits = ChildEdits::from([("child-32000".to_owned(), Some(replacement))]);
    let changed = sparse_edit(&mut store, parent, &edits);
    let overlay = child_map(&store, changed);
    assert!(matches!(
        raw::read(&store, overlay).expect("overlay"),
        RawMap::Diff { base: shared, entry } if shared == base && entry.value == replacement
    ));
    assert_eq!(
        map_entry(&store, overlay, "child-32000").unwrap(),
        Some(replacement)
    );
    assert_eq!(
        map_entry(&store, base, "child-32000").unwrap(),
        Some(original)
    );

    let edits = ChildEdits::from([
        ("child-00001".to_owned(), None),
        ("added".to_owned(), Some(replacement)),
    ]);
    let changed = sparse_edit(&mut store, changed, &edits);
    let updated = child_map(&store, changed);
    let buckets = |identifier| {
        let RawMap::Branch { buckets, .. } = raw::read(&store, identifier).expect("branch") else {
            panic!("expected a branch");
        };
        buckets
    };
    // At most three paths change: add, remove, and fold the previous diff.
    let shared = buckets(base)
        .into_iter()
        .zip(buckets(updated))
        .filter(|(before, after)| before.is_some() && before == after)
        .count();
    assert!(shared >= 29, "{shared} shared root buckets");
    assert_eq!(
        NodeState::new(&store, changed).child_node_count().unwrap(),
        64_000
    );
    let entries = map_entries(&store, updated).expect("enumerate");
    assert_eq!(entries.len(), 64_000);
    for entry in entries {
        assert_ne!(entry.name, "child-00001");
        let expected = match entry.name.as_str() {
            "added" | "child-32000" => replacement,
            _ => original,
        };
        assert_eq!(entry.value, expected, "{}", entry.name);
    }
    for name in ["added", "child-32000"] {
        assert_eq!(map_entry(&store, updated, name).unwrap(), Some(replacement));
    }
    assert_eq!(map_entry(&store, updated, "child-00001").unwrap(), None);
}

#[test]
fn same_child_replacements_do_not_stack_diffs_and_reverting_reuses_the_base() {
    let (mut store, parent, original, replacement) = many_children(33);
    let base = child_map(&store, parent);
    let edit = |value| ChildEdits::from([("child-00012".to_owned(), Some(value))]);
    let changed = sparse_edit(&mut store, parent, &edit(replacement));
    let repeated = sparse_edit(&mut store, changed, &edit(replacement));
    assert!(matches!(
        raw::read(&store, child_map(&store, repeated)).unwrap(),
        RawMap::Diff { base: shared, .. } if shared == base
    ));
    let reverted = sparse_edit(&mut store, repeated, &edit(original));
    assert_eq!(child_map(&store, reverted), base);
}

#[test]
fn stacked_diffs_keep_the_newest_value_and_explicit_deletions_when_collapsing_to_a_leaf() {
    let (mut store, parent, original, replacement) = many_children(33);
    let base = child_map(&store, parent);
    let mut entries = raw::entries(&store, base).unwrap();
    let mut writer = new_writer();
    let mut overlay = base;
    for (index, value) in [(0, original), (1, replacement), (0, replacement)] {
        let entry = &entries[index];
        overlay = writer
            .write_map_diff(entry.hash, entry.key, value, overlay)
            .unwrap();
    }
    let previous = writer
        .write_node(None, &[], &ChildNodesToWrite::ManyExistingMap(overlay), &[])
        .unwrap();
    store.segments.extend(writer.finish().unwrap().segments);

    let removed = entries.remove(1);
    entries[0].value = replacement;
    let edited = sparse_edit(
        &mut store,
        previous,
        &ChildEdits::from([(removed.name, None)]),
    );
    let updated = child_map(&store, edited);
    assert!(matches!(
        raw::read(&store, updated).unwrap(),
        RawMap::Leaf { .. }
    ));
    assert_eq!(raw::entries(&store, updated).unwrap(), entries);
}

#[test]
fn removals_preserve_the_surviving_diff_value_when_switching_templates() {
    let (mut store, parent, _, replacement) = many_children(2);
    let name = "child-00000";
    let changed = sparse_edit(
        &mut store,
        parent,
        &ChildEdits::from([(name.to_owned(), Some(replacement))]),
    );
    let mut edits = ChildEdits::from([("child-00001".to_owned(), None)]);
    let single = sparse_edit(&mut store, changed, &edits);
    let node = NodeState::new(&store, single);
    assert_eq!(node.child_node_count().unwrap(), 1);
    assert_eq!(
        node.child_node(name).unwrap().unwrap().record_identifier(),
        replacement
    );
    edits.insert(name.to_owned(), None);
    let empty = sparse_edit(&mut store, changed, &edits);
    assert_eq!(NodeState::new(&store, empty).child_node_count().unwrap(), 0);
}
