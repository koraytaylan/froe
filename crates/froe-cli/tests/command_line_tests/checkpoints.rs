//! Checkpoint commands operate on existing repositories only.

use super::{TestDirectory, populate};
use crate::filesystem_snapshot::directory_snapshot;
use froe::writer::record_writer::ChildNodesToWrite;
use froe::writer::store_writer::WritableRepository;
use std::path::Path;
use std::process::{Command, Output};

fn checkpoint(store: &Path, action: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["checkpoint", action])
        .arg(store)
        .args(args)
        .arg("--yes")
        .output()
        .expect("run checkpoint command")
}

#[test]
fn checkpoint_commands_leave_missing_and_empty_destinations_untouched() {
    let directory = TestDirectory::new("checkpoint-missing");
    let store = directory.path.join("missing");
    let invalid = checkpoint(&store, "create", &["--lifetime-milliseconds", "0"]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("lifetime must be positive"));
    assert!(!store.exists());

    for (action, args) in [
        ("create", &[][..]),
        ("remove", &["absent"][..]),
        ("remove-all", &[][..]),
        ("remove-unreferenced", &[][..]),
    ] {
        for path in [&store, &directory.path] {
            let output = checkpoint(path, action, args);
            assert!(!output.status.success(), "{action}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("existing store"),
                "{output:?}"
            );
            assert_eq!(std::fs::read_dir(&directory.path).unwrap().count(), 0);
        }
    }
}

#[test]
fn checkpoint_creation_and_removal_still_persist_in_existing_stores() {
    let directory = TestDirectory::new("checkpoint-existing");
    populate(&directory.path);
    let created = checkpoint(&directory.path, "create", &[]);
    assert!(created.status.success(), "{created:?}");
    for count in [1, 0] {
        let removed = checkpoint(&directory.path, "remove-all", &[]);
        assert!(removed.status.success(), "{removed:?}");
        assert_eq!(
            String::from_utf8(removed.stdout).unwrap().trim(),
            format!("removed {count} checkpoints")
        );
    }
}

#[test]
fn checkpoint_confirmation_accepts_affirmative_piped_input_and_refuses_eof() {
    for (answer, expected_count) in [
        ("", 0),
        ("\n", 0),
        ("n\n", 0),
        ("y\n", 1),
        ("YES\n", 1),
        (" yes \n", 1),
        ("Y\n", 1),
    ] {
        let directory = TestDirectory::new("checkpoint-piped-confirmation");
        let path = &directory.path;
        populate(path);
        let before = directory_snapshot(path);
        let mut command = Command::new(env!("CARGO_BIN_EXE_froe"));
        command.args(["checkpoint", "create"]).arg(path);
        let mut child = super::InteractiveCleanup::spawn_command(command);
        child.send(answer.as_bytes(), "supplying a scripted answer");
        let result = child.finish(); // closes the pipe, delivering EOF
        assert_eq!(
            result.status.success(),
            expected_count == 1,
            "answer {answer:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            froe::Repository::open(path)
                .unwrap()
                .checkpoints()
                .unwrap()
                .len(),
            expected_count
        );
        if expected_count == 0 {
            assert_eq!(directory_snapshot(path), before);
        }
        if answer.is_empty() {
            assert!(String::from_utf8_lossy(&result.stderr).contains("rerun with --yes"));
        }
    }
}

#[test]
fn checkpoint_commands_validate_the_head_before_writable_startup() {
    let directory = TestDirectory::new("checkpoint-invalid-journal");
    let path = &directory.path;
    for bytes in [
        "not-a-revision root 1\n",
        "00000000-0000-4000-a000-000000000000:1 root 1\n",
    ] {
        std::fs::write(path.join("journal.log"), bytes).unwrap();
        for action in ["create", "remove-all"] {
            let result = checkpoint(path, action, &[]);
            assert!(!result.status.success(), "{result:?}");
            assert_eq!(std::fs::read_dir(path).unwrap().count(), 1);
            assert_eq!(
                std::fs::read_to_string(path.join("journal.log")).unwrap(),
                bytes
            );
        }
    }

    // Even when taking the existing lock is harmless, an unresolved
    // revision must not trigger a manifest upgrade or archive recovery.
    std::fs::write(path.join("repo.lock"), []).unwrap();
    std::fs::write(path.join("manifest"), "store.version=1\n").unwrap();
    let result = checkpoint(path, "remove-unreferenced", &[]);
    assert!(!result.status.success(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(path.join("manifest")).unwrap(),
        "store.version=1\n"
    );
    assert_eq!(std::fs::read_dir(path).unwrap().count(), 3);
}

#[test]
fn checkpoint_commands_reject_missing_content_root_records_before_writable_startup() {
    let directory = TestDirectory::new("checkpoint-missing-root-record");
    let path = &directory.path;
    let store = WritableRepository::open(path).expect("open store");
    let mut writer = store.record_writer(store.writing_generation().expect("generation"));
    let mut missing_root = writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
        .expect("write a node to identify the segment");
    missing_root.record_number = 999_999;
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: missing_root,
            },
            &[],
        )
        .expect("write super-root");
    assert_eq!(head.segment, missing_root.segment);
    writer.finish().expect("finish writing records");
    assert!(store.compare_and_set_head(store.head(), head));
    store.close().expect("close store");

    // A version-one manifest exposes any upgrade attempted under an existing lock.
    std::fs::write(path.join("manifest"), "store.version=1\n").unwrap();
    let lock = path.join("repo.lock");
    for existing_lock in [true, false] {
        if !existing_lock {
            std::fs::remove_file(&lock).expect("remove repository lock");
        }
        let before = directory_snapshot(path);
        let result = checkpoint(path, "create", &[]);
        assert!(!result.status.success(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains(&format!("content root {missing_root}")),
            "{result:?}"
        );
        assert_eq!(directory_snapshot(path), before);
    }
}

#[cfg(unix)]
#[test]
fn a_closed_stdout_cannot_interrupt_checkpoint_archive_finalization() {
    let directory = TestDirectory::new("checkpoint-closed-stdout");
    populate(&directory.path);
    let run = |action: &str| {
        let (reader, writer) = std::io::pipe().expect("stdout pipe");
        drop(reader);
        let result = Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["checkpoint", action, "--yes", "--silent"])
            .arg(&directory.path)
            .stdout(writer)
            .output()
            .expect("run with closed stdout");
        assert!(result.status.success(), "{result:?}");
        let warning = String::from_utf8(result.stderr).unwrap();
        assert!(warning.contains("Could not write the result"), "{warning}");
        warning
    };
    let receipt = run("create");
    {
        let repository = froe::Repository::open(&directory.path).unwrap();
        let checkpoints = repository.checkpoints().unwrap();
        assert_eq!(checkpoints.len(), 1);
        assert!(receipt.contains(&checkpoints[0].0));
        assert!(receipt.contains(&repository.head_record_identifier().to_string()));
    }
    assert!(run("remove-all").contains("removed 1 checkpoints"));
    let repository = froe::Repository::open(&directory.path).expect("reopen");
    assert!(repository.checkpoints().unwrap().is_empty());
    for archive in repository.archives() {
        assert!(archive.index().is_some(), "{:?}", archive.recovery_reason());
    }
}

#[test]
fn a_checkpoint_rewind_requires_explicit_permission_and_confirmation() {
    use std::io::Write as _;

    let directory = TestDirectory::new("checkpoint-fallback");
    let path = &directory.path;
    populate(path);
    assert!(checkpoint(path, "create", &[]).status.success());
    let revision = froe::Repository::open(path)
        .unwrap()
        .head_journal_entry()
        .revision_text
        .clone();
    let mut journal = std::fs::OpenOptions::new()
        .append(true)
        .open(path.join("journal.log"))
        .unwrap();
    writeln!(journal, "00000000-0000-4000-a000-000000000000:1 root 42").unwrap();
    drop(journal);
    std::fs::write(path.join("manifest"), "store.version=1\n").unwrap();
    let before = directory_snapshot(path);
    for (action, args) in [
        ("create", &[][..]),
        ("remove", &["absent"][..]),
        ("remove-all", &[][..]),
        ("remove-unreferenced", &[][..]),
    ] {
        let result = checkpoint(path, action, args);
        assert!(!result.status.success(), "{result:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains(&revision) && stderr.contains("--allow-older-head"),
            "{stderr}"
        );
        assert_eq!(directory_snapshot(path), before);
    }
    let cancelled = Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["checkpoint", "remove-all", "--allow-older-head"])
        .arg(path)
        .output()
        .unwrap();
    assert!(!cancelled.status.success());
    assert!(String::from_utf8_lossy(&cancelled.stderr).contains("--yes"));
    assert_eq!(directory_snapshot(path), before);

    let result = checkpoint(path, "remove-all", &["--allow-older-head", "--silent"]);
    assert!(result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains(&format!("using older head {revision}"))
    );
    assert!(
        froe::Repository::open(path)
            .unwrap()
            .checkpoints()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn checkpoint_approval_does_not_transfer_to_a_different_head() {
    let directory = TestDirectory::new("checkpoint-changed-after-approval");
    let path = &directory.path;
    populate(path);
    let head = froe::Repository::open(path)
        .unwrap()
        .head_record_identifier();
    assert!(checkpoint(path, "create", &[]).status.success());
    let before = directory_snapshot(path);
    let result = WritableRepository::open_existing_at_with_progress(
        path,
        head,
        &mut froe::DiscardedProgress,
    );
    let Err(problem) = result else {
        panic!("accepted a different head")
    };
    assert!(problem.to_string().contains("changed"), "{problem}");
    assert_eq!(directory_snapshot(path), before);
}

fn pending_removal(path: &Path, action: &str, count: &str) -> super::InteractiveCleanup {
    let mut command = Command::new(env!("CARGO_BIN_EXE_froe"));
    command.args(["--silent", "checkpoint", action]).arg(path);
    let mut pending = super::InteractiveCleanup::spawn_command(command);
    pending.expect_prompt("checkpoint confirmation", &[count, "revision", "Continue?"]);
    pending
}

#[test]
fn interactive_removal_preserves_checkpoints_created_during_confirmation() {
    for (action, count) in [
        ("remove-all", "1 total"),
        ("remove-unreferenced", "1 unreferenced checkpoint"),
    ] {
        let directory = TestDirectory::new(action);
        let path = &directory.path;
        populate(path);
        assert!(checkpoint(path, "create", &[]).status.success());
        let mut pending = pending_removal(path, action, count);
        assert!(checkpoint(path, "create", &[]).status.success());
        let before = directory_snapshot(path);
        pending.send(b"y\n", "confirming the original revision");
        let result = pending.finish();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("checkpoint base changed"));
        assert_eq!(directory_snapshot(path), before);
        assert_eq!(
            froe::Repository::open(path)
                .unwrap()
                .checkpoints()
                .unwrap()
                .len(),
            2
        );
    }
}

#[test]
fn interactive_approval_never_authorizes_a_new_torn_tail() {
    use std::io::Write as _;
    for suffix in ["torn", " ro", " ro\n", " root 12", " root"] {
        let directory = TestDirectory::new("checkpoint-torn-after-prompt");
        let path = &directory.path;
        populate(path);
        assert!(checkpoint(path, "create", &[]).status.success());
        let head = froe::Repository::open(path)
            .unwrap()
            .head_record_identifier();
        let mut pending = pending_removal(path, "remove-all", "1 total");
        let tail = if suffix == "torn" {
            suffix.to_owned()
        } else {
            format!("{head}{suffix}")
        };
        std::fs::OpenOptions::new()
            .append(true)
            .open(path.join("journal.log"))
            .unwrap()
            .write_all(tail.as_bytes())
            .unwrap();
        let before = directory_snapshot(path);
        pending.send(b"y\n", "confirming the original journal");
        let result = pending.finish();
        assert!(!result.status.success(), "{suffix:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains("--allow-older-head"), "{stderr}");
        assert_eq!(directory_snapshot(path), before);
    }
}

#[test]
fn incomplete_resolved_tip_is_refused_before_checkpoint_confirmation() {
    let directory = TestDirectory::new("checkpoint-incomplete-preview");
    let path = &directory.path;
    populate(path);
    let head = froe::Repository::open(path)
        .unwrap()
        .head_record_identifier();
    std::fs::write(path.join("journal.log"), format!("{head} ro")).unwrap();
    let before = directory_snapshot(path);
    let mut command = Command::new(env!("CARGO_BIN_EXE_froe"));
    command.args(["--silent", "checkpoint", "create"]).arg(path);
    let result = super::InteractiveCleanup::spawn_command(command).finish();
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("journal tip is unresolved or incomplete"),
        "{stderr}"
    );
    assert!(!stderr.contains("Continue?"), "{stderr}");
    assert_eq!(directory_snapshot(path), before);
}

#[test]
fn incomplete_resolved_tip_requires_checkpoint_opt_in_even_with_yes() {
    let directory = TestDirectory::new("checkpoint-incomplete-yes");
    let path = &directory.path;
    populate(path);
    let head = froe::Repository::open(path)
        .unwrap()
        .head_record_identifier();
    std::fs::write(path.join("journal.log"), format!("{head} root 12")).unwrap();
    std::fs::write(path.join("manifest"), "store.version=1\n").unwrap();
    for existing_lock in [true, false] {
        if !existing_lock {
            std::fs::remove_file(path.join("repo.lock")).unwrap();
        }
        let before = directory_snapshot(path);
        let result = checkpoint(path, "create", &[]);
        assert!(!result.status.success(), "{result:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains("--allow-older-head"), "{stderr}");
        assert_eq!(directory_snapshot(path), before);
    }
    let result = checkpoint(path, "create", &["--allow-older-head", "--silent"]);
    assert!(result.status.success(), "{result:?}");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("incomplete journal tip"), "{stderr}");
    let repository = froe::Repository::open(path).expect("reopen");
    assert!(repository.has_complete_journal_tip());
    assert_eq!(repository.checkpoints().unwrap().len(), 1);
}

#[test]
fn complete_historical_tip_allows_checkpoint_creation() {
    let directory = TestDirectory::new("checkpoint-historical");
    let path = &directory.path;
    populate(path);
    let head = froe::Repository::open(path)
        .unwrap()
        .head_record_identifier();
    std::fs::write(path.join("journal.log"), format!("{head} root\n")).unwrap();
    let result = checkpoint(path, "create", &[]);
    assert!(result.status.success(), "{result:?}");
    let repository = froe::Repository::open(path).expect("reopen");
    assert_eq!(repository.checkpoints().unwrap().len(), 1);
}
