//! Fail a real archive write in the CLI child and compare its diagnostic
//! with the journal and checkpoints reopened by the parent.

use super::{TestDirectory, WritableRepository, populate};
use froe::Repository;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;

fn limited_write(args: &[&str], limit: libc::rlim_t) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_froe"));
    command.args(args).args(["--yes", "--silent"]);
    // SAFETY: only async-signal-safe calls, confined to the child.
    unsafe {
        command.pre_exec(move || {
            if libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR
                || libc::setrlimit(
                    libc::RLIMIT_FSIZE,
                    &libc::rlimit {
                        rlim_cur: limit,
                        rlim_max: limit,
                    },
                ) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = command.output().expect("run limited writer");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("input/output error"), "{error}");
    error
}

fn fail_close(store: &Path, args: &[&str]) -> (String, Repository) {
    let before = store.exists().then(|| {
        Repository::open(store)
            .unwrap()
            .head_journal_entry()
            .revision_text
            .clone()
    });
    // These tiny fixtures fit the segment and journal below 4 KiB, but
    // the archive's metadata, index and end blocks cross the limit.
    let error = limited_write(args, 4096);
    let reopened = Repository::open(store).unwrap();
    let after = &reopened.head_journal_entry().revision_text;
    assert_ne!(before.as_ref(), Some(after));
    let previous = before.map_or_else(
        || "no previous journal head".to_owned(),
        |head| format!("previous head {head}"),
    );
    for detail in [
        &format!("Committed head {after} ({previous})"),
        "closing the store failed",
        "Do not retry blindly",
        "froe check --strict",
        "froe journal",
        "froe checkpoints",
    ] {
        assert!(error.contains(detail), "{error}");
    }
    (error, reopened)
}

#[test]
fn checkpoint_close_failure_names_the_committed_change() {
    let create = TestDirectory::new("create-close");
    populate(&create.path);
    let (error, store) = fail_close(
        &create.path,
        &["checkpoint", "create", create.path.to_str().unwrap()],
    );
    let name = &store.checkpoints().unwrap()[0].0;
    assert!(
        error.contains(&format!("created checkpoint {name}")),
        "{error}"
    );

    let remove = TestDirectory::new("remove-close");
    populate(&remove.path);
    let writer = WritableRepository::open(&remove.path).unwrap();
    let name = froe::writer::create_checkpoint(&writer, 1_000_000, &[]).unwrap();
    writer.close().unwrap();
    let (error, store) = fail_close(
        &remove.path,
        &["checkpoint", "remove", remove.path.to_str().unwrap(), &name],
    );
    assert!(store.checkpoints().unwrap().is_empty());
    assert!(
        error.contains("removed checkpoint") && error.contains(&name),
        "{error}"
    );
}

#[test]
fn copy_close_failure_names_the_source_and_committed_target() {
    let source = TestDirectory::new("copy-close-source");
    populate(&source.path);
    let source_revision = Repository::open(&source.path)
        .unwrap()
        .head_journal_entry()
        .revision_text
        .clone();
    let directory = TestDirectory::new("copy-close-target");
    for operation in ["backup", "restore"] {
        for existing in [true, false] {
            let path = directory.path.join(format!("{operation}-{existing}"));
            if existing {
                std::fs::create_dir(&path).unwrap();
                populate(&path);
            }
            let (error, _) = fail_close(
                &path,
                &[
                    operation,
                    source.path.to_str().unwrap(),
                    path.to_str().unwrap(),
                ],
            );
            assert!(
                error.contains(&format!("{operation} (source revision {source_revision})")),
                "{error}"
            );
        }
    }
}

#[test]
fn a_failed_segment_write_does_not_claim_a_commit() {
    let directory = TestDirectory::new("before-commit");
    populate(&directory.path);
    let before = std::fs::read(directory.path.join("journal.log")).unwrap();
    let error = limited_write(
        &["checkpoint", "create", directory.path.to_str().unwrap()],
        512,
    );
    assert!(!error.contains("Committed head"), "{error}");
    assert!(!error.contains("created checkpoint"), "{error}");
    assert_eq!(
        std::fs::read(directory.path.join("journal.log")).unwrap(),
        before
    );
}
