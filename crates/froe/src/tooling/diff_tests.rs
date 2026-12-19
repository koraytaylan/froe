use super::{NodeDifference, PropertyChange, diff_properties, diff_revisions};
use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::writer::record_writer::test_support::new_writer;
use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
use crate::writer::store_writer::WritableRepository;

struct TestDirectory {
    path: std::path::PathBuf,
}

impl TestDirectory {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("froe-diff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Self { path }
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Writes a `/content` node with the given title and child names,
/// returns the head revision string.
fn write_revision(directory: &std::path::Path, title: &str, children: &[&str]) -> String {
    let store = WritableRepository::open(directory).expect("open");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let mut child_nodes = Vec::new();
    for name in children {
        let child = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("child");
        child_nodes.push(((*name).to_owned(), child));
    }
    let value = writer.write_string(title).expect("value");
    let child_structure = if child_nodes.is_empty() {
        ChildNodesToWrite::Zero
    } else {
        ChildNodesToWrite::Many(child_nodes)
    };
    let content = writer
        .write_node(
            Some("nt:unstructured"),
            &[],
            &child_structure,
            &[PropertyToWrite {
                name: "title".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(value),
            }],
        )
        .expect("content");
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "content".to_owned(),
                node: content,
            },
            &[],
        )
        .expect("root");
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("super root");
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.close().expect("close");
    format!("{}:{}", head.segment, head.record_number as i32)
}

/// Writes a revision whose content is one chain `levels` deep, with the
/// deepest node carrying `title`, and returns its revision string.
fn write_deep_revision(directory: &std::path::Path, title: &str, levels: usize) -> String {
    let store = WritableRepository::open(directory).expect("open");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let value = writer.write_string(title).expect("value");
    let mut node = writer
        .write_node(
            Some("nt:unstructured"),
            &[],
            &ChildNodesToWrite::Zero,
            &[PropertyToWrite {
                name: "title".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(value),
            }],
        )
        .expect("deepest");
    for _ in 0..levels {
        node = writer
            .write_node(
                Some("nt:unstructured"),
                &[],
                &ChildNodesToWrite::One {
                    name: "down".to_owned(),
                    node,
                },
                &[],
            )
            .expect("level");
    }
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "content".to_owned(),
                node,
            },
            &[],
        )
        .expect("root");
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("super root");
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.close().expect("close");
    format!("{}:{}", head.segment, head.record_number as i32)
}

#[test]
fn a_tree_deeper_than_any_call_stack_diffs_whole() {
    // On the 2 MiB stack a spawned thread gets by default. The diff used
    // to recurse twice a level and overflowed here around 1600.
    let handle = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let directory = TestDirectory::new("deep-chain");
            let before = write_deep_revision(&directory.path, "original", 60_000);
            let after = write_deep_revision(&directory.path, "changed", 60_000);
            let differences = diff_revisions(&directory.path, &before, &after, "/")
                .expect("a deep diff completes rather than aborting");
            // The chains are identical except for the title on the
            // deepest node, so exactly one difference is correct — and
            // reaching it means the walk descended the whole chain and
            // built the path the whole way down.
            let [NodeDifference::PropertyChanged { path, .. }] = differences.as_slice() else {
                panic!("expected one property change, got {differences:?}");
            };
            assert_eq!(
                path.matches('/').count(),
                60_001,
                "the change is reported at the bottom of the chain, at {path}"
            );
        })
        .expect("spawn");
    handle.join().expect("the walk stays off the call stack");
}

#[test]
fn detects_property_and_child_changes() {
    let directory = TestDirectory::new("changes");
    let before = write_revision(&directory.path, "original", &["alpha"]);
    let after = write_revision(&directory.path, "updated", &["alpha", "beta"]);

    let differences = diff_revisions(&directory.path, &before, &after, "/content").expect("diff");

    let title_changed = differences.iter().any(|difference| {
        matches!(
            difference,
            NodeDifference::PropertyChanged {
                change: PropertyChange::Changed { before, after },
                ..
            } if before.name == "title"
                && before.values
                    == PropertyValues::Single(PropertyValue::String("original".to_owned()))
                && after.values
                    == PropertyValues::Single(PropertyValue::String("updated".to_owned()))
        )
    });
    assert!(
        title_changed,
        "the title change is reported: {differences:?}"
    );

    // The "beta" child was added.
    let beta_added = differences.iter().any(|difference| {
        matches!(difference, NodeDifference::NodeAdded { path } if path == "/content/beta")
    });
    assert!(beta_added, "the added child is reported: {differences:?}");
}

#[test]
fn identical_revisions_have_no_differences() {
    let directory = TestDirectory::new("identical");
    let revision = write_revision(&directory.path, "same", &["child"]);
    let differences =
        diff_revisions(&directory.path, &revision, &revision, "/content").expect("diff");
    assert!(differences.is_empty(), "no differences: {differences:?}");
}

/// Writes a `/content` node carrying one single-valued property
/// (`single_prop = "x"`) and one empty multi-valued property
/// (`multi_prop`), both of the given types.
fn write_typed_revision(
    directory: &std::path::Path,
    single_type: PropertyType,
    multiple_type: PropertyType,
) -> String {
    let store = WritableRepository::open(directory).expect("open");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let single_value = writer.write_string("x").expect("value");
    let content = writer
        .write_node(
            Some("nt:unstructured"),
            &[],
            &ChildNodesToWrite::Zero,
            &[
                PropertyToWrite {
                    name: "single_prop".to_owned(),
                    property_type: single_type,
                    values: PropertyValuesToWrite::Single(single_value),
                },
                PropertyToWrite {
                    name: "multi_prop".to_owned(),
                    property_type: multiple_type,
                    values: PropertyValuesToWrite::Multiple(Vec::new()),
                },
            ],
        )
        .expect("content");
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "content".to_owned(),
                node: content,
            },
            &[],
        )
        .expect("root");
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("super root");
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.close().expect("close");
    format!("{}:{}", head.segment, head.record_number as i32)
}

#[test]
fn detects_type_only_property_changes() {
    let directory = TestDirectory::new("type-changes");
    let before = write_typed_revision(&directory.path, PropertyType::String, PropertyType::String);
    let after = write_typed_revision(&directory.path, PropertyType::Name, PropertyType::Long);

    let differences = diff_revisions(&directory.path, &before, &after, "/content").expect("diff");

    let type_of = |name: &str| {
        differences.iter().find_map(|difference| match difference {
            NodeDifference::PropertyChanged {
                change: PropertyChange::Changed { before, after },
                ..
            } if before.name == name => Some((before.property_type, after.property_type)),
            _ => None,
        })
    };
    assert_eq!(
        type_of("single_prop"),
        Some((PropertyType::String, PropertyType::Name)),
        "a same-bytes String-to-Name retype is reported: {differences:?}"
    );
    assert_eq!(
        type_of("multi_prop"),
        Some((PropertyType::String, PropertyType::Long)),
        "an empty String[]-to-Long[] retype is reported: {differences:?}"
    );
}

#[test]
fn head_resolves_to_the_newest_revision() {
    let directory = TestDirectory::new("head");
    let before = write_revision(&directory.path, "first", &[]);
    write_revision(&directory.path, "second", &[]);
    let differences = diff_revisions(&directory.path, &before, "head", "/content").expect("diff");
    assert!(
        !differences.is_empty(),
        "the title differs between the revisions"
    );
}

#[test]
fn entries_of_one_name_pair_by_record_then_in_order() {
    use super::{DiffWork, child_pairs_to_visit};
    use crate::hashing::map_entry_hash;

    let mut writer = new_writer();
    let leaf = |writer: &mut crate::writer::record_writer::RecordWriter<_>| {
        writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .unwrap()
    };
    let kept = leaf(&mut writer);
    let mut dropped_node = leaf(&mut writer);
    while dropped_node == kept {
        dropped_node = leaf(&mut writer);
    }
    let key = writer.write_string("a").unwrap();
    let other = writer.write_string("b").unwrap();
    // Before: two entries "a" and one "b"; after: the second "a" and "b".
    let mut before_entries = vec![
        (map_entry_hash("a"), "a".to_owned(), key, dropped_node),
        (map_entry_hash("a"), "a".to_owned(), key, kept),
        (map_entry_hash("b"), "b".to_owned(), other, kept),
    ];
    let before_map = writer.write_map_leaf(&mut before_entries, 0).unwrap();
    let mut after_entries = vec![
        (map_entry_hash("a"), "a".to_owned(), key, kept),
        (map_entry_hash("b"), "b".to_owned(), other, kept),
    ];
    let after_map = writer.write_map_leaf(&mut after_entries, 0).unwrap();
    let before = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::ManyExistingMap(before_map),
            &[],
        )
        .unwrap();
    let after = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::ManyExistingMap(after_map),
            &[],
        )
        .unwrap();
    let store = writer.finish().unwrap();
    let before = NodeState::new(&store, before);
    let after = NodeState::new(&store, after);
    let (skipped, pairs) = child_pairs_to_visit(&before, &after, 0, false, None).unwrap();
    assert_eq!(skipped, 2);
    assert!(matches!(
        pairs.unwrap().as_slice(),
        [DiffWork::Visit { before: Some(node), after: None, child: Some((0, name)), .. }]
            if node.record_identifier() == dropped_node && name == "a"
    ));
    assert!(
        child_pairs_to_visit(&before, &after, 0, true, None)
            .unwrap()
            .1
            .is_none()
    );
    let (skipped, pairs) = child_pairs_to_visit(&before, &before, 0, true, None).unwrap();
    assert_eq!(skipped, 3);
    assert!(pairs.unwrap().is_empty());
}

#[test]
fn a_sparse_change_schedules_only_the_different_child_but_charges_all_pairs() {
    use super::{DiffWork, MAXIMUM_DIFF_VISITS, child_pairs_to_visit, count_visits};
    let mut writer = new_writer();
    let kept = writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
        .unwrap();
    let replacement = writer
        .write_node(Some("nt:folder"), &[], &ChildNodesToWrite::Zero, &[])
        .unwrap();
    let mut entries: Vec<_> = (0..4096).map(|i| (format!("item{i}"), kept)).collect();
    let old = writer
        .write_node(None, &[], &ChildNodesToWrite::Many(entries.clone()), &[])
        .unwrap();
    entries[45].1 = replacement;
    let new = writer
        .write_node(None, &[], &ChildNodesToWrite::Many(entries), &[])
        .unwrap();
    let store = writer.finish().unwrap();
    let before = NodeState::new(&store, old);
    let after = NodeState::new(&store, new);
    let (skipped, pairs) = child_pairs_to_visit(&before, &after, 30_000, true, None).unwrap();
    assert_eq!(skipped, 4095);
    assert!(matches!(
        pairs.unwrap().as_slice(),
        [DiffWork::Visit { child: Some((30_000, name)), .. }] if name == "item45"
    ));
    let mut visits = MAXIMUM_DIFF_VISITS - 100;
    let mut observer = crate::progress::DiscardedProgress;
    assert!(count_visits(&mut visits, skipped as u64, &mut observer).is_err());
    assert_eq!(visits, MAXIMUM_DIFF_VISITS + 1);
}

fn build_wide_property_nodes(
    property_count: usize,
) -> (
    crate::writer::memory_segments::MemorySegments,
    crate::segment::SegmentIdentifier,
    crate::segment::record::RecordIdentifier,
    crate::segment::record::RecordIdentifier,
) {
    let mut writer = new_writer();
    let shared_value = writer.write_string("same").expect("write shared");
    // Isolate the common record so its reads are observable independently
    // of all template, list, and other value records.
    writer.flush_current_segment().unwrap();
    let before_changed = writer.write_string("old").expect("write old");
    let after_changed = writer.write_string("new").expect("write new");
    let removed_value = writer.write_string("gone").expect("write removed");
    let added_value = writer.write_string("here").expect("write added");

    let mut before_props = Vec::with_capacity(property_count + 1);
    let mut after_props = Vec::with_capacity(property_count + 1);
    for index in 0..property_count {
        let name = format!("prop_{index:04}");
        let unchanged = index != property_count / 2;
        before_props.push(PropertyToWrite {
            name: name.clone(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(if unchanged {
                shared_value
            } else {
                before_changed
            }),
        });
        after_props.push(PropertyToWrite {
            name,
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(if unchanged {
                shared_value
            } else {
                after_changed
            }),
        });
    }
    before_props.push(PropertyToWrite {
        name: "removed_prop".to_owned(),
        property_type: PropertyType::String,
        values: PropertyValuesToWrite::Single(removed_value),
    });
    after_props.push(PropertyToWrite {
        name: "added_prop".to_owned(),
        property_type: PropertyType::String,
        values: PropertyValuesToWrite::Single(added_value),
    });

    let before_node = writer
        .write_node(
            Some("nt:unstructured"),
            &[],
            &ChildNodesToWrite::Zero,
            &before_props,
        )
        .expect("write before");
    let after_node = writer
        .write_node(
            Some("nt:unstructured"),
            &[],
            &ChildNodesToWrite::Zero,
            &after_props,
        )
        .expect("write after");
    (
        writer.finish().expect("finish"),
        shared_value.segment,
        before_node,
        after_node,
    )
}

#[test]
fn wide_property_diff_skips_shared_values() {
    let (segments, shared_segment, before_node, after_node) = build_wide_property_nodes(5_000);
    let store = crate::content::provider::tests::CountingSegmentProvider::new(&segments);
    let before_state = NodeState::new(&store, before_node);
    let after_state = NodeState::new(&store, after_node);
    let mut differences = Vec::new();
    diff_properties(
        super::InlineComparison::Content(&store),
        &before_state,
        &after_state,
        "/wide",
        &mut super::DiffVisitor::Nodes(&mut |difference| differences.push(difference)),
    )
    .expect("diff wide properties");
    assert_eq!(store.segment_reads_for(shared_segment), 0);
    assert_eq!(differences.len(), 3, "{differences:?}");
    assert!(differences.iter().any(|difference| {
        matches!(
            difference,
            NodeDifference::PropertyChanged {
                path,
                change: PropertyChange::Changed { before, after },
            } if path == "/wide"
                && before.name == "prop_2500"
                && before.values == PropertyValues::Single(PropertyValue::String("old".to_owned()))
                && after.values == PropertyValues::Single(PropertyValue::String("new".to_owned()))
        )
    }));
    assert!(differences.iter().any(|difference| {
        matches!(
            difference,
            NodeDifference::PropertyChanged {
                path,
                change: PropertyChange::Added(property),
            } if path == "/wide"
                && property.name == "added_prop"
                && property.values
                    == PropertyValues::Single(PropertyValue::String("here".to_owned()))
        )
    }));
    assert!(differences.iter().any(|difference| {
        matches!(
            difference,
            NodeDifference::PropertyChanged {
                path,
                change: PropertyChange::Removed(property),
            } if path == "/wide"
                && property.name == "removed_prop"
                && property.values
                    == PropertyValues::Single(PropertyValue::String("gone".to_owned()))
        )
    }));
}

#[cfg(unix)]
#[test]
fn export_diff_uses_the_pinned_regular_archive_mappings() {
    let directory = TestDirectory::new("diff-pinned");
    let before = write_revision(&directory.path, "one", &[]);
    write_revision(&directory.path, "two", &[]);
    let repository = crate::store::Repository::open_regular(&directory.path).unwrap();
    // Compaction can remove the old pathname while a reader holds the mapping.
    std::fs::rename(
        directory.path.join("data00000a.tar"),
        directory.path.join("retired"),
    )
    .unwrap();
    let mut changes = Vec::new();
    super::diff_export_paths(
        &repository,
        crate::journal::parse_record_identifier_text(&before).unwrap(),
        "/content",
        Some(0),
        &mut |change| changes.push(change),
    )
    .unwrap();
    assert!(matches!(
        changes.as_slice(),
        [super::PathDifference::Node(
            NodeDifference::PropertyChanged { .. }
        )]
    ));
}

#[cfg(unix)]
#[test]
fn diff_revisions_rejects_symlinked_archive_and_journal() {
    let archive_dir = TestDirectory::new("diff-symlink-archive");
    let revision = write_revision(&archive_dir.path, "only", &[]);
    let archive_path = archive_dir.path.join("data00000a.tar");
    let displaced_archive = archive_dir.path.join("outside");
    std::fs::rename(&archive_path, &displaced_archive).expect("move archive outside");
    std::os::unix::fs::symlink(&displaced_archive, &archive_path).expect("symlink archive");

    let archive_err = diff_revisions(&archive_dir.path, &revision, &revision, "/content")
        .expect_err("diff_revisions must reject symlinked archive");
    assert!(
        matches!(archive_err, crate::error::Error::InvalidFormat { .. }),
        "expected InvalidFormat, got {archive_err:?}"
    );

    let permissive = crate::store::Repository::open(&archive_dir.path).unwrap();
    let error = super::diff_export_paths(
        &permissive,
        permissive.head_record_identifier(),
        "/content",
        None,
        &mut |_| {},
    )
    .expect_err("a permissive open cannot bypass the regular archive check");
    assert!(matches!(error, crate::error::Error::InvalidFormat { .. }));
    let journal_dir = TestDirectory::new("diff-symlink-journal");
    let revision = write_revision(&journal_dir.path, "only", &[]);
    let journal_path = journal_dir.path.join("journal.log");
    let displaced_journal = journal_dir.path.join("outside.journal");
    std::fs::rename(&journal_path, &displaced_journal).expect("move journal outside");
    std::os::unix::fs::symlink(&displaced_journal, &journal_path).expect("symlink journal");

    let journal_err = diff_revisions(&journal_dir.path, &revision, "head", "/content")
        .expect_err("diff_revisions must reject symlinked journal");
    assert!(
        matches!(journal_err, crate::error::Error::InvalidFormat { .. }),
        "expected InvalidFormat, got {journal_err:?}"
    );
}

#[test]
fn sibling_paths_restore_the_scoped_prefix_after_visits_and_removals() {
    let directory = TestDirectory::new("sibling-prefix");
    let before = write_revision(&directory.path, "old", &["a", "b", "kept"]);
    let after = write_revision(&directory.path, "new", &["kept", "longer", "c"]);
    let mut paths: Vec<_> = diff_revisions(&directory.path, &before, &after, "/content")
        .unwrap()
        .into_iter()
        .filter_map(|difference| match difference {
            NodeDifference::NodeAdded { path } | NodeDifference::NodeRemoved { path } => Some(path),
            NodeDifference::PropertyChanged { .. } => None,
        })
        .collect();
    paths.sort();
    assert_eq!(
        paths,
        ["/content/a", "/content/b", "/content/c", "/content/longer"]
    );
}

fn property_changes(before: &NodeState<'_>, after: &NodeState<'_>) -> Vec<PropertyChange> {
    let mut changes = Vec::new();
    diff_properties(
        super::InlineComparison::Content(before.provider()),
        before,
        after,
        "/",
        &mut super::DiffVisitor::Nodes(&mut |difference| {
            let NodeDifference::PropertyChanged { change, .. } = difference else {
                panic!("unexpected node event");
            };
            changes.push(change);
        }),
    )
    .unwrap();
    changes
}

#[test]
fn duplicate_slots_match_by_occurrence_even_when_records_swap() {
    let mut writer = new_writer();
    let first = writer.write_string("first").unwrap();
    let second = writer.write_string("second").unwrap();
    let property = |name: &str, value| PropertyToWrite {
        name: name.to_owned(),
        property_type: PropertyType::String,
        values: PropertyValuesToWrite::Single(value),
    };
    let old = writer
        .write_node(
            Some("old"),
            &[],
            &ChildNodesToWrite::Zero,
            &[
                property("a", first),
                property("a", second),
                property("b", first),
                property("c", first),
                property("jcr:primaryType", first),
            ],
        )
        .unwrap();
    let new = writer
        .write_node(
            Some("new"),
            &[],
            &ChildNodesToWrite::Zero,
            &[
                property("a", second),
                property("a", first),
                property("a", second),
                property("jcr:primaryType", second),
            ],
        )
        .unwrap();
    let store = writer.finish().unwrap();
    let before = NodeState::new(&store, old);
    let after = NodeState::new(&store, new);
    let original = before.properties().unwrap();
    let updated = after.properties().unwrap();
    let changed = |old: usize, new: usize| PropertyChange::Changed {
        before: original[old].clone(),
        after: updated[new].clone(),
    };
    // The synthetic primary type occurs first. The stored one follows
    // the single-letter slots in Java hash order.
    assert_eq!(
        property_changes(&before, &after),
        [
            changed(0, 0),
            changed(1, 1),
            changed(2, 2),
            PropertyChange::Added(updated[3].clone()),
            changed(5, 4),
            PropertyChange::Removed(original[3].clone()),
            PropertyChange::Removed(original[4].clone()),
        ]
    );
}

#[test]
fn the_same_record_requires_matching_type_and_arity() {
    let mut writer = new_writer();
    // Four zero bytes are both a counted list of size zero and a string
    // with length zero, depending on the template.
    let empty = writer.write_counted_list(&[]).unwrap();
    let write = |property_type, values| PropertyToWrite {
        name: "value".to_owned(),
        property_type,
        values,
    };
    let mut node = |property| {
        writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[property])
            .unwrap()
    };
    let single = node(write(
        PropertyType::String,
        PropertyValuesToWrite::Single(empty),
    ));
    let multiple = node(write(
        PropertyType::String,
        PropertyValuesToWrite::PreservedSlot {
            value_slot: empty,
            is_multiple: true,
        },
    ));
    let name = node(write(
        PropertyType::Name,
        PropertyValuesToWrite::Single(empty),
    ));
    let store = writer.finish().unwrap();
    let before = NodeState::new(&store, single);
    for other in [multiple, name] {
        let after = NodeState::new(&store, other);
        assert_eq!(
            property_changes(&before, &after),
            [PropertyChange::Changed {
                before: before.property("value").unwrap().unwrap(),
                after: after.property("value").unwrap().unwrap(),
            }]
        );
    }
}
