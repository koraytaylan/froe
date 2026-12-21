//! Regression coverage for checkpoint absence caching across journal entries.

use super::*;
use crate::tooling::check::test_support::{CountingProvider, TestDirectory};
use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
use crate::writer::store_writer::WritableRepository;

/// Write distinct super-roots with one shared checkpoint container, then a
/// historical container with a different snapshot for one checkpoint.
fn checkpoint_history(
    store: &WritableRepository,
) -> (
    Vec<RecordIdentifier>,
    Vec<String>,
    RecordIdentifier,
    RecordIdentifier,
) {
    let generation = store.writing_generation().unwrap();
    let mut writer = store.record_writer(generation);
    let empty = writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
        .unwrap();
    let present = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "new".into(),
                node: empty,
            },
            &[],
        )
        .unwrap();
    writer.finish().unwrap();

    let mut writer = store.record_writer(generation);
    let mut checkpoint = |snapshot| {
        writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".into(),
                    node: snapshot,
                },
                &[],
            )
            .unwrap()
    };
    let absent_checkpoint = checkpoint(empty);
    let present_checkpoint = checkpoint(present);
    let names: Vec<_> = (0..20).map(|index| format!("checkpoint-{index}")).collect();
    let mut entries: Vec<_> = names
        .iter()
        .map(|name| (name.clone(), absent_checkpoint))
        .collect();
    let shared_container = writer
        .write_node(None, &[], &ChildNodesToWrite::Many(entries.clone()), &[])
        .unwrap();
    entries[0].1 = present_checkpoint;
    let older_container = writer
        .write_node(None, &[], &ChildNodesToWrite::Many(entries), &[])
        .unwrap();
    writer.finish().unwrap();

    let mut writer = store.record_writer(generation);
    let mut heads = Vec::new();
    for index in 0..100 {
        let value = writer.write_string(&index.to_string()).unwrap();
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "new".into(),
                    node: empty,
                },
                &[PropertyToWrite {
                    name: "version".into(),
                    property_type: crate::content::property::PropertyType::String,
                    values: PropertyValuesToWrite::Single(value),
                }],
            )
            .unwrap();
        let container = if index == 0 {
            older_container
        } else {
            shared_container
        };
        heads.push(
            writer
                .write_node(
                    None,
                    &[],
                    &ChildNodesToWrite::Many(vec![
                        ("root".into(), root),
                        ("checkpoints".into(), container),
                    ]),
                    &[],
                )
                .unwrap(),
        );
    }
    writer.finish().unwrap();
    (heads, names, shared_container, empty)
}

#[test]
fn unchanged_checkpoint_container_does_not_repeat_absent_path_lookups() {
    let directory = TestDirectory::new("checkpoint-absence");
    let store = WritableRepository::open(&directory.path).unwrap();
    let (heads, names, container, _) = checkpoint_history(&store);
    let provider = CountingProvider::new(&store);
    let mut paths = build_paths_to_check(&["/new".into()], &names);
    let mut checkpoints = CheckpointPathChecks::new(paths.split_off(1));
    let checks = SubtreeChecks {
        binaries: BinaryCheck::RecordsOnly,
        stable_identifiers: false,
        external: None,
    };
    let check = |checkpoints: &mut CheckpointPathChecks, index: usize| {
        let head = heads[index];
        let entry = JournalEntry {
            revision_text: head.to_string(),
            timestamp_milliseconds: index as i64,
        };
        checkpoints.check_revision(
            &NodeState::new(&provider, head),
            &entry,
            checks,
            &mut PackedRecordSet::new(),
            &mut VerifiedNodeCount::new(&mut DiscardedProgress),
        )
    };
    assert!(!check(&mut checkpoints, heads.len() - 1));
    let first_reads = provider.reads_of(container.segment);
    assert!(first_reads >= names.len());
    for index in (1..heads.len() - 1).rev() {
        assert!(!check(&mut checkpoints, index));
    }
    assert_eq!(
        provider.reads_of(container.segment),
        first_reads,
        "no checkpoint container reads on distinct heads sharing it"
    );
    assert!(!check(&mut checkpoints, 0));
    assert_eq!(
        checkpoints.paths[0].verdict.latest_good_revision.as_deref(),
        Some(heads[0].to_string().as_str())
    );

    // Exercise the public journal walk too, including revision accounting
    // and the newest failures retained for the historical match.
    store.close().unwrap();
    let journal = heads
        .iter()
        .enumerate()
        .fold(String::new(), |mut journal, (index, head)| {
            use std::fmt::Write;
            writeln!(journal, "{head} root {index}").unwrap();
            journal
        });
    std::fs::write(directory.path.join("journal.log"), journal).unwrap();
    let report = check_consistency(
        &directory.path,
        &["/new".into()],
        BinaryCheck::RecordsOnly,
        0,
    )
    .unwrap();
    assert_eq!(report.checked_revisions, heads.len());
    assert_eq!(report.skipped_revisions, 0);
    assert_eq!(report.overall_revision, None);
    assert_eq!(report.checkpoint_paths.len(), names.len());
    assert_eq!(
        report.head_paths[0].latest_good_revision.as_deref(),
        Some(heads.last().unwrap().to_string().as_str())
    );
    for (name, verdicts) in report.checkpoint_paths {
        assert_eq!(
            verdicts[0].newest_failure.as_deref(),
            Some("path does not exist")
        );
        assert_eq!(
            verdicts[0].latest_good_revision,
            (name == names[0]).then(|| heads[0].to_string())
        );
        assert_eq!(
            verdicts[0].latest_good_timestamp_milliseconds,
            (name == names[0]).then_some(0)
        );
    }
}

#[test]
fn a_checkpoint_path_read_error_is_retried_under_the_same_container() {
    let directory = TestDirectory::new("checkpoint-retry");
    let store = WritableRepository::open(&directory.path).unwrap();
    let (heads, names, _, snapshot) = checkpoint_history(&store);
    let mut provider = CountingProvider::hiding(&store, snapshot.segment);
    let mut paths = build_paths_to_check(&["/new".into()], &names);
    let mut checkpoints = CheckpointPathChecks::new(paths.split_off(1));
    let checks = SubtreeChecks {
        binaries: BinaryCheck::RecordsOnly,
        stable_identifiers: false,
        external: None,
    };
    let check =
        |checkpoints: &mut CheckpointPathChecks, provider: &CountingProvider<'_>, index: usize| {
            checkpoints.check_revision(
                &NodeState::new(provider, heads[index]),
                &JournalEntry {
                    revision_text: heads[index].to_string(),
                    timestamp_milliseconds: index as i64,
                },
                checks,
                &mut PackedRecordSet::new(),
                &mut VerifiedNodeCount::new(&mut DiscardedProgress),
            )
        };
    assert!(!check(&mut checkpoints, &provider, 99));
    let failed_reads = provider.reads_of(snapshot.segment);
    assert!(failed_reads > 0);
    assert_eq!(checkpoints.retry.len(), names.len());
    let newest_failure = checkpoints.paths[0].verdict.newest_failure.clone();
    provider.hidden = None;
    assert!(!check(&mut checkpoints, &provider, 98));
    assert!(provider.reads_of(snapshot.segment) > failed_reads);
    assert!(
        checkpoints.retry.is_empty(),
        "successful absence can now be cached"
    );
    assert_eq!(checkpoints.paths[0].verdict.newest_failure, newest_failure);
}
