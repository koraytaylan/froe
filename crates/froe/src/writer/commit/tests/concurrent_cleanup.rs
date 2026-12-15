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
