//! The guards of the apply path that no batch reaches on its own: the
//! planned head checked under the lock, the plan's generated values
//! checked against the ones written, and the verification before and
//! after publication. Each test tampers with what the guard compares, as
//! a lock that did not hold or a record that did not read back would.

use super::{PreparedEdit, apply_edit, verify_after_reopen, verify_published};
use crate::store::Repository;
use crate::writer::content_edit::fixture::operations;
use crate::writer::content_edit::operation_tests::{
    Scratch, assert_changed_binary_refused, files, set_binary_file, write_edit_fixture,
};
use crate::writer::content_edit::session::values::GeneratedKind;
use crate::writer::content_edit::{EditOptions, StagedBatch};

const SET_TITLE: &str = r#"{"op":"set","path":"/content/page","property":"jcr:title","value":{"type":"String","value":"Welcome"}}"#;

fn head(directory: &std::path::Path) -> crate::segment::record::RecordIdentifier {
    Repository::open(directory)
        .unwrap()
        .head_record_identifier()
}

fn has_node(directory: &std::path::Path, path: &str) -> bool {
    Repository::open(directory)
        .unwrap()
        .node_at_path(path)
        .unwrap()
        .is_some()
}

#[test]
fn a_head_other_than_the_planned_one_under_the_lock_is_refused() {
    let scratch = Scratch::new("planned-head");
    write_edit_fixture(&scratch.0);
    let head_before = head(&scratch.0);
    let mut prepared =
        PreparedEdit::prepare(&scratch.0, operations(&[SET_TITLE]), EditOptions::default())
            .unwrap();
    // As if the head had moved after the plan while the lock was held.
    prepared.plan.staged.head_before = crate::journal::parse_record_identifier_text(
        "0a0a0a0a-0a0a-4a0a-8a0a-0a0a0a0a0a0a.00000010",
    )
    .unwrap();
    let error = prepared
        .apply()
        .expect_err("an apply over another head than the planned one was published");
    assert!(
        error
            .to_string()
            .contains("the head moved while the edit held the lock"),
        "{error}"
    );
    assert_eq!(head(&scratch.0), head_before);
}

#[test]
fn values_generated_under_the_lock_other_than_the_plans_are_refused() {
    const ADD_REFERENCEABLE: &str = r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#;
    let scratch = Scratch::new("generated-stop");
    write_edit_fixture(&scratch.0);
    let head_before = head(&scratch.0);
    let mut prepared = PreparedEdit::prepare(
        &scratch.0,
        operations(&[ADD_REFERENCEABLE]),
        EditOptions::default(),
    )
    .unwrap();
    // The plan shown lacks its random `jcr:uuid`: the apply draws a fresh
    // one, which the confirmed plan never showed.
    let generated = &mut prepared.plan.staged.generated;
    let identifier = generated
        .iter()
        .position(|value| value.kind == GeneratedKind::Identifier)
        .expect("the referenceable node draws a jcr:uuid");
    generated.remove(identifier);
    let error = prepared
        .apply()
        .expect_err("values the plan did not show were published");
    assert!(
        error
            .to_string()
            .contains("generated other values under the lock than the plan shown"),
        "{error}"
    );
    assert_eq!(head(&scratch.0), head_before);
    assert!(!has_node(&scratch.0, "/content/n"));
}

#[test]
fn a_file_absent_from_the_locked_plan_cannot_supply_applied_bytes() {
    let scratch = Scratch::new("unplanned-file");
    let store = scratch.0.join("store");
    write_edit_fixture(&store);
    let file = scratch.0.join("unplanned.bin");
    std::fs::write(&file, b"new").unwrap();
    let mut prepared =
        PreparedEdit::prepare(&store, operations(&[SET_TITLE]), EditOptions::default()).unwrap();
    prepared.operations = vec![set_binary_file("/content/page", "data", &file)];
    assert_changed_binary_refused(prepared, &file);
}

#[test]
fn created_blob_ids_must_match_even_when_the_file_is_unchanged() {
    let scratch = Scratch::new("changed-blob-plan");
    let store = scratch.0.join("store");
    let data_store = scratch.0.join("datastore");
    std::fs::create_dir(&data_store).unwrap();
    write_edit_fixture(&store);
    let file = scratch.0.join("data.bin");
    std::fs::write(&file, vec![7; 16_512]).unwrap();
    let mut prepared = PreparedEdit::prepare(
        &store,
        vec![set_binary_file("/content/page", "data", &file)],
        EditOptions {
            data_store: Some(super::DataStoreOptions::new(data_store)),
            ..EditOptions::default()
        },
    )
    .unwrap();
    let original = prepared.plan.staged.head_before;
    prepared.plan.staged.created_binaries.clear();
    let error = prepared
        .apply()
        .expect_err("the unplanned id was published");
    assert!(
        error.to_string().contains("created other binaries"),
        "{error}"
    );
    assert_eq!(head(&store), original);
}

/// An applied `SET_TITLE`: the store, its outcome's batch and heads.
fn applied(name: &str) -> (Scratch, StagedBatch, usize) {
    let scratch = Scratch::new(name);
    write_edit_fixture(&scratch.0);
    let outcome = apply_edit(&scratch.0, operations(&[SET_TITLE]), EditOptions::default()).unwrap();
    let journal_lines = crate::journal::read_journal(&scratch.0.join("journal.log"))
        .unwrap()
        .len();
    (scratch, outcome.staged, journal_lines)
}

#[test]
fn a_head_that_does_not_reach_the_written_records_fails_verification() {
    let (scratch, staged, _) = applied("verify-published");
    let head_after = staged.head_after.unwrap();
    let repository = Repository::open(&scratch.0).unwrap();
    verify_published(&repository, head_after, &staged).expect("the published batch verifies");
    // A change whose written record the head does not reach.
    let mut tampered = staged.clone();
    let change = tampered
        .changes
        .iter_mut()
        .find(|change| !change.path.is_root())
        .expect("a changed node below the root");
    change.after = change.before;
    let error = verify_published(&repository, head_after, &tampered)
        .expect_err("a record the head does not reach verified");
    assert!(error.to_string().contains("the batch wrote"), "{error}");
}

#[test]
fn a_reopen_finding_other_than_one_new_journal_line_fails_verification() {
    let (scratch, staged, journal_lines) = applied("reopen-journal");
    let head_after = staged.head_after.unwrap();
    let before = files(&scratch.0);
    verify_after_reopen(&scratch.0, head_after, &staged, journal_lines - 1)
        .expect("the published batch verifies after a reopen");
    // The same journal, counted as if the edit had appended nothing.
    let error = verify_after_reopen(&scratch.0, head_after, &staged, journal_lines)
        .expect_err("a journal without the edit's line verified");
    assert!(error.to_string().contains("journal lines"), "{error}");
    assert_eq!(
        files(&scratch.0),
        before,
        "verification wrote into the store"
    );
}

#[cfg(unix)]
#[test]
fn plan_edit_and_verify_after_reopen_reject_symlinked_archive_or_journal() {
    use crate::writer::content_edit::plan_edit;

    let scratch = Scratch::new("plan-edit-symlink-tar");
    write_edit_fixture(&scratch.0);
    let outside = Scratch::new("plan-edit-symlink-outside");
    let external_tar = outside.0.join("data00000a.tar");
    std::fs::copy(scratch.0.join("data00000a.tar"), &external_tar).unwrap();
    std::fs::remove_file(scratch.0.join("data00000a.tar")).unwrap();
    std::os::unix::fs::symlink(&external_tar, scratch.0.join("data00000a.tar")).unwrap();

    let error = plan_edit(
        &scratch.0,
        &operations(&[SET_TITLE]),
        &EditOptions::default(),
    )
    .expect_err("plan_edit must reject symlinked data*.tar");
    assert!(
        error.to_string().contains("not a regular file"),
        "unexpected error: {error}"
    );

    let (applied_scratch, staged, journal_lines) = applied("reopen-symlink-journal");
    let head_after = staged.head_after.unwrap();
    let external_journal = outside.0.join("journal.log");
    std::fs::copy(applied_scratch.0.join("journal.log"), &external_journal).unwrap();
    std::fs::remove_file(applied_scratch.0.join("journal.log")).unwrap();
    std::os::unix::fs::symlink(&external_journal, applied_scratch.0.join("journal.log")).unwrap();

    let error = verify_after_reopen(&applied_scratch.0, head_after, &staged, journal_lines - 1)
        .expect_err("verify_after_reopen must reject symlinked journal.log");
    assert!(
        error.to_string().contains("not a regular file"),
        "unexpected error: {error}"
    );
}
