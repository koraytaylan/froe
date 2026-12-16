//! An unavailable journal tip must not silently change the source of a copy.

use std::path::Path;
use std::process::{Command, Output};

use super::filesystem_snapshot::directory_snapshot;
use super::{TestDirectory, populate};

fn populate_with_older_head(directory: &Path) -> String {
    populate(directory);
    let revision = froe::Repository::open(directory)
        .expect("source")
        .head_journal_entry()
        .revision_text
        .clone();
    // The selected revision occurs twice. Its later entry supplies the
    // timestamp. The torn line at the end yields no journal entry.
    std::fs::write(
        directory.join("journal.log"),
        format!(
            "{revision} root 12\n{revision} root 123\ninvalid root 456\n\
             00000000-0000-0007-a000-000000000007:0 root 999\ntorn"
        ),
    )
    .expect("journal");
    revision
}

fn assert_warned(output: &Output, revision: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("warning: using older head {revision}")),
        "{stderr}"
    );
    assert!(
        stderr.contains("skipping 2 newer journal entries"),
        "{stderr}"
    );
}

#[test]
fn summary_uses_the_selected_entry_timestamp_and_warns_even_when_silent() {
    let source = TestDirectory::new("summary-older-source");
    let revision = populate_with_older_head(&source.path);
    let output = Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["--silent", "summary"])
        .arg(&source.path)
        .output()
        .expect("summary");
    assert!(output.status.success(), "{output:?}");
    assert_warned(&output, &revision);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("head              {revision}")),
        "{stdout}"
    );
    assert!(
        stdout.contains("head written      1970-01-01T00:00:00.123Z"),
        "{stdout}"
    );
}

#[test]
fn restoring_an_older_head_requires_both_permission_and_confirmation() {
    let source = TestDirectory::new("restore-older-source");
    let target = TestDirectory::new("restore-older-target");
    let revision = populate_with_older_head(&source.path);
    populate(&target.path);
    let before = directory_snapshot(&target.path);
    for flag in ["--yes", "--allow-older-head"] {
        let output = Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", "restore", flag])
            .arg(&source.path)
            .arg(&target.path)
            .output()
            .expect("restore without both permissions");
        assert!(!output.status.success(), "{output:?}");
        assert_warned(&output, &revision);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let missing = if flag == "--yes" {
            "--allow-older-head"
        } else {
            "--yes"
        };
        assert!(stderr.contains(missing), "{stderr}");
        assert_eq!(directory_snapshot(&target.path), before);
    }
}

#[test]
fn backup_and_authorized_restore_report_the_source_revision_they_copied() {
    let source = TestDirectory::new("copy-older-source");
    let revision = populate_with_older_head(&source.path);
    let before = directory_snapshot(&source.path);
    let parent = TestDirectory::new("copy-older-targets");
    for operation in ["backup", "restore"] {
        let target = parent.path.join(operation);
        let mut command = Command::new(env!("CARGO_BIN_EXE_froe"));
        command.args(["--silent", operation, "--yes"]);
        if operation == "restore" {
            command.arg("--allow-older-head");
        }
        let output = command
            .arg(&source.path)
            .arg(&target)
            .output()
            .expect("copy");
        assert!(output.status.success(), "{output:?}");
        assert_warned(&output, &revision);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(&format!("source revision {revision}")),
            "{stdout}"
        );
        let copy = froe::Repository::open(&target).expect("read copy");
        assert!(
            copy.node_at_path("/content")
                .expect("read content")
                .is_some()
        );
        assert_eq!(directory_snapshot(&source.path), before);
    }
}

#[test]
fn a_revision_without_its_separator_is_a_torn_tail_even_if_its_record_exists() {
    let source = TestDirectory::new("torn-source");
    populate(&source.path);
    let journal = source.path.join("journal.log");
    let original = std::fs::read_to_string(&journal).unwrap();
    let revision = original.split_whitespace().next().unwrap();
    let target = TestDirectory::new("torn-target");
    let destination = target.path.join("store");
    std::fs::write(&journal, format!("{original}\r\n{revision}")).unwrap();
    let restore = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", "restore", "--yes"])
            .args(flags)
            .arg(&source.path)
            .arg(&destination)
            .output()
            .unwrap()
    };
    let refused = restore(&[]);
    let message = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success());
    assert!(
        message.contains("unparsed journal tail") && message.contains("--allow-older-head"),
        "{message}"
    );
    for copy in [froe::backup, froe::restore] {
        let problem = copy(&source.path, &destination).unwrap_err();
        assert!(
            problem.to_string().contains("unparsed journal tail"),
            "{problem}"
        );
    }
    assert!(!destination.exists());
    let accepted = restore(&["--allow-older-head"]);
    assert!(accepted.status.success(), "{accepted:?}");
    assert!(
        froe::Repository::open(&destination)
            .unwrap()
            .node_at_path("/content")
            .unwrap()
            .is_some()
    );
}

#[test]
fn ordinary_mutation_plans_and_writes_refuse_a_fallback_head() {
    let directory = TestDirectory::new("unresolved-edit-base");
    let store = &directory.path;
    let revision = populate_with_older_head(store);
    let before = directory_snapshot(store);
    for (command, arguments) in [
        (&["set"][..], &["/content", "title", "new"][..]),
        (&["index", "reindex"][..], &[][..]),
        (&["index", "import"][..], &["--input", "."][..]),
    ] {
        for mode in ["--dry-run", "--yes"] {
            let output = Command::new(env!("CARGO_BIN_EXE_froe"))
                .args(command)
                .arg(store)
                .args(arguments)
                .arg(mode)
                .output()
                .unwrap();
            assert!(!output.status.success(), "{output:?}");
            let message = String::from_utf8_lossy(&output.stderr);
            assert!(
                message.contains(&format!("refusing to publish from older head {revision}")),
                "{command:?} {mode}: {message}"
            );
            assert_eq!(directory_snapshot(store), before);
        }
    }
}
