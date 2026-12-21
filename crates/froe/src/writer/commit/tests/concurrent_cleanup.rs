use super::{
    Repository, TestDirectory, WritableRepository, create_checkpoint, install_async_reference,
    journal_line_count, list_checkpoints,
};
use crate::error::Error;
use crate::writer::commit::remove_unreferenced_checkpoints_at;

#[test]
fn cleanup_lists_only_the_checkpoints_in_its_captured_head() {
    let directory = TestDirectory::new("cleanup-captured-list");
    let store = WritableRepository::open(&directory.path).expect("bootstrap");
    let captured_head = store.head_node();

    let checkpoint = create_checkpoint(&store, 1_000_000, &[]).expect("create checkpoint");
    install_async_reference(&store, &checkpoint);
    let updated_head = store.head();
    let lines_before = journal_line_count(&directory);

    assert_eq!(
        remove_unreferenced_checkpoints_at(&store, &captured_head).expect("empty snapshot"),
        0
    );
    assert_eq!(store.head(), updated_head);
    assert_eq!(journal_line_count(&directory), lines_before);
    let remaining = list_checkpoints(&store).expect("list");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].name, checkpoint);
    store.close().expect("close");
}

#[test]
fn cleanup_refuses_to_remove_a_checkpoint_referenced_after_head_capture() {
    let directory = TestDirectory::new("cleanup-stale-head");
    let store = WritableRepository::open(&directory.path).expect("bootstrap");
    let checkpoint = create_checkpoint(&store, 1_000_000, &[]).expect("create checkpoint");
    let captured_head = store.head_node();

    install_async_reference(&store, &checkpoint);
    let updated_head = store.head();
    let lines_before = journal_line_count(&directory);

    let error = remove_unreferenced_checkpoints_at(&store, &captured_head)
        .expect_err("a removal based on the old head must fail");
    assert!(matches!(
        error,
        Error::InvalidFormat { details } if details == "the head moved while removing checkpoints"
    ));
    assert_eq!(store.head(), updated_head);
    assert_eq!(journal_line_count(&directory), lines_before);
    store.close().expect("close");

    let repository = Repository::open(&directory.path).expect("reopen read-only");
    assert_eq!(repository.head_record_identifier(), updated_head);
    let remaining = repository.checkpoints().expect("persisted checkpoints");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].0, checkpoint);
}

#[test]
fn recovery_cannot_select_a_capacity_rejected_checkpoint_change() {
    use crate::journal::MAX_JOURNAL_BYTES;
    use crate::writer::{recover_journal, remove_all_checkpoints};

    let directory = TestDirectory::new("capacity-recovery");
    let store = WritableRepository::open(&directory.path).unwrap();
    let retained = create_checkpoint(&store, 1_000_000, &[]).unwrap();
    let committed = store.head();
    let path = directory.path.join("journal.log");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(MAX_JOURNAL_BYTES)
        .unwrap();

    for result in [
        create_checkpoint(&store, 1_000_000, &[]).map(|_| ()),
        remove_all_checkpoints(&store).map(|_| ()),
    ] {
        assert!(
            matches!(result, Err(Error::InvalidFormat { details }) if details.contains("maximum size"))
        );
        assert_eq!(store.head(), committed);
    }
    store.close().unwrap();
    let recovered = recover_journal(&directory.path).unwrap();
    assert_eq!(recovered.candidates_examined, 1);
    assert_eq!(recovered.recovered_head, committed);
    let repo = Repository::open(&directory.path).unwrap();
    let checkpoints = repo.checkpoints().unwrap();
    assert_eq!(checkpoints.len(), 1);
    assert_eq!(checkpoints[0].0, retained);
}

#[test]
fn checkpoint_creation_uses_the_reviewed_expiry_cutoff_even_when_time_passes() {
    use crate::writer::commit::{CheckpointCreationPlan, create_checkpoint_from_plan};

    let directory = TestDirectory::new("creation-cutoff");
    let store = WritableRepository::open(&directory.path).unwrap();
    let checkpoint = create_checkpoint(&store, 1, &[]).unwrap();
    let timestamp = list_checkpoints(&store).unwrap()[0]
        .expires_milliseconds
        .unwrap();

    // At the exact deadline the strict expiry comparison still keeps it.
    // Set that cutoff directly so scheduling cannot race the preview.
    let plan = CheckpointCreationPlan::at(&store.head_node(), timestamp).unwrap();
    assert_eq!(plan.cleanup(), &[]);
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert_eq!(
        CheckpointCreationPlan::new(&store.head_node())
            .unwrap()
            .cleanup()[0]
            .name,
        checkpoint
    );
    let fresh = create_checkpoint_from_plan(&store, 1_000_000, &[], plan).unwrap();
    let remaining = list_checkpoints(&store).unwrap();
    assert_eq!(remaining.len(), 2);
    assert!(remaining.iter().any(|item| item.name == checkpoint));
    let new = remaining.iter().find(|item| item.name == fresh).unwrap();
    assert!(new.created_milliseconds.unwrap() > timestamp);
    assert_eq!(
        new.expires_milliseconds.unwrap() - new.created_milliseconds.unwrap(),
        1_000_000
    );
    store.close().unwrap();
}

#[test]
fn creation_rejects_stale_cleanup_when_a_lane_starts_referencing_the_checkpoint() {
    use crate::writer::commit::{CheckpointCreationPlan, create_checkpoint_from_plan};

    let directory = TestDirectory::new("creation-stale-lane");
    let store = WritableRepository::open(&directory.path).unwrap();
    let checkpoint = create_checkpoint(&store, 1, &[]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let plan = CheckpointCreationPlan::new(&store.head_node()).unwrap();
    assert!(plan.cleanup()[0].references.is_empty());
    install_async_reference(&store, &checkpoint);
    let head = store.head();
    let error = create_checkpoint_from_plan(&store, 1_000_000, &[], plan).unwrap_err();
    assert!(error.to_string().contains("checkpoint base changed"));
    assert_eq!(store.head(), head);
    assert_eq!(list_checkpoints(&store).unwrap()[0].name, checkpoint);
    store.close().unwrap();
}
