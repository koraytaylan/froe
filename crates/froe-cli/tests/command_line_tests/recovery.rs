//! An unavailable journal tip must not silently change the source of a copy.

use std::io::{Seek as _, SeekFrom, Write as _};
use std::path::Path;
use std::process::{Command, Output};

use super::filesystem_snapshot::directory_snapshot;
use super::{InteractiveCleanup, TestDirectory, populate};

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
fn content_reads_stop_at_the_head_but_still_warn_about_the_tail() {
    let store = TestDirectory::new("content-head-only");
    let revision = populate_with_older_head(&store.path);
    // Only a scan that continues past the resolved head exceeds the budget.
    let journal = store.path.join("journal.log");
    let mut history = b" \n".repeat(65_537);
    history.extend(std::fs::read(&journal).unwrap());
    std::fs::write(journal, history).unwrap();
    let run = |name: &str, arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", name])
            .arg(&store.path)
            .args(arguments)
            .output()
            .unwrap()
    };
    for output in [
        run("get", &["/content"]),
        run("node", &["/content"]),
        run("tree", &["/content"]),
        run("export", &[]),
        run("checkpoints", &[]),
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", "checkpoint", "list"])
            .arg(&store.path)
            .output()
            .unwrap(),
    ] {
        assert!(output.status.success(), "{output:?}");
        assert_ne!(output.stdout, b"");
        assert_warned(&output, &revision);
        assert!(String::from_utf8_lossy(&output.stderr).contains("unparsed journal tail"));
    }
    // Even a syntax error must reach the query engine after the warnings.
    let query = run("query", &["select * fro"]);
    assert_eq!(query.status.code(), Some(3), "{query:?}");
    assert_warned(&query, &revision);
    assert!(String::from_utf8_lossy(&query.stderr).contains("unparsed journal tail"));
    for output in [run("summary", &[]), run("journal", &["--limit", "1"])] {
        assert!(!output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("lines shorter than 39 bytes"));
    }
}

#[test]
fn head_only_reads_enforce_the_scanned_line_budget_and_whole_file_size_limit() {
    let store = TestDirectory::new("head-only-limits");
    populate(&store.path);
    let journal = store.path.join("journal.log");
    let original = std::fs::read(&journal).unwrap();
    let read = || {
        froe::store::RepositoryHead::open_with_progress(&store.path, &mut froe::DiscardedProgress)
    };
    let mut bytes = original.clone();
    bytes.extend(b" \n".repeat(65_536));
    std::fs::write(&journal, &bytes).unwrap();
    assert_eq!(read().unwrap().skipped_journal_entries(), 65_536);
    bytes.extend_from_slice(b" \n");
    std::fs::write(&journal, &bytes).unwrap();
    assert!(
        read()
            .unwrap_err()
            .to_string()
            .contains("lines shorter than 39 bytes")
    );

    // Put a good head at the end so the size check alone can reject it.
    let mut file = std::fs::File::create(&journal).unwrap();
    file.seek(SeekFrom::Start(64 * 1024 * 1024 - original.len() as u64))
        .unwrap();
    file.write_all(b"\n").unwrap();
    file.write_all(&original).unwrap();
    assert!(
        read()
            .unwrap_err()
            .to_string()
            .contains("exceeds maximum size")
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
fn authorized_backup_and_restore_report_the_source_revision_they_copied() {
    let source = TestDirectory::new("copy-older-source");
    let revision = populate_with_older_head(&source.path);
    let before = directory_snapshot(&source.path);
    let parent = TestDirectory::new("copy-older-targets");
    for operation in ["backup", "restore"] {
        let target = parent.path.join(operation);
        let mut command = Command::new(env!("CARGO_BIN_EXE_froe"));
        command.args(["--silent", operation, "--yes", "--allow-older-head"]);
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
fn copying_a_resolved_but_incomplete_tip_requires_explicit_permission() {
    let source = TestDirectory::new("copy-incomplete-source");
    let parent = TestDirectory::new("copy-incomplete-target");
    populate(&source.path);
    let revision = froe::Repository::open(&source.path)
        .unwrap()
        .head_record_identifier();
    let journal = source.path.join("journal.log");
    for (operation, copy) in ["backup", "restore"]
        .into_iter()
        .zip([froe::backup, froe::restore])
    {
        let target = parent.path.join(operation);
        let run = |flags: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_froe"))
                .args(["--silent", operation, "--yes"])
                .args(flags)
                .arg(&source.path)
                .arg(&target)
                .output()
                .unwrap()
        };
        for suffix in [" ro", " root 123", " root \n", " \n"] {
            std::fs::write(&journal, format!("{revision}{suffix}")).unwrap();
            let error = copy(&source.path, &target).unwrap_err();
            assert!(error.to_string().contains("incomplete"), "{error}");
            let refused = run(&[]);
            let stderr = String::from_utf8_lossy(&refused.stderr);
            assert!(!refused.status.success(), "{refused:?}");
            assert!(stderr.contains("--allow-older-head"), "{stderr}");
            assert!(!target.exists());
        }
        let accepted = run(&["--allow-older-head"]);
        let stderr = String::from_utf8_lossy(&accepted.stderr);
        assert!(accepted.status.success(), "{accepted:?}");
        assert!(stderr.contains("incomplete journal tip"), "{stderr}");
        assert!(stderr.contains(&revision.to_string()), "{stderr}");

        std::fs::write(&journal, format!("{revision} root\r\n")).unwrap();
        let historical = run(&[]);
        assert!(historical.status.success(), "{historical:?}");
    }
}

#[test]
fn ordinary_mutation_plans_and_writes_refuse_a_fallback_head() {
    let directory = TestDirectory::new("unresolved-edit-base");
    let store = &directory.path;
    let revision = populate_with_older_head(store);
    assert_mutations_refused(
        store,
        &format!("refusing to publish from older head {revision}"),
    );
}

#[test]
fn ordinary_mutation_plans_and_writes_refuse_an_incomplete_resolved_tip() {
    let directory = TestDirectory::new("incomplete-edit-base");
    let store = &directory.path;
    populate(store);
    let head = froe::Repository::open(store)
        .unwrap()
        .head_record_identifier();
    std::fs::write(store.join("journal.log"), format!("{head} ro")).unwrap();
    assert_mutations_refused(store, &format!("refusing to publish from head {head}"));
}

fn assert_mutations_refused(store: &Path, expected_message: &str) {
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
                message.contains(expected_message),
                "{command:?} {mode}: {message}"
            );
            assert_eq!(directory_snapshot(store), before);
        }
    }
}

#[test]
fn backup_preserves_a_newer_target_until_the_operator_accepts_the_fallback() {
    let source = TestDirectory::new("backup-rewind-source");
    let parent = TestDirectory::new("backup-rewind-target");
    let target = parent.path.join("backup");
    populate(&source.path);
    let journal = source.path.join("journal.log");
    let older = std::fs::read_to_string(&journal).unwrap();
    super::revise(&source.path);
    let backup = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", "backup"])
            .arg(&source.path)
            .arg(&target)
            .args(flags)
            .output()
            .unwrap()
    };
    let copied = backup(&["--yes"]);
    assert!(copied.status.success(), "{copied:?}");
    let before = directory_snapshot(&target);
    let revision = older.split_whitespace().next().unwrap();
    for tail in [
        &format!("{revision} root 123")[..],
        &format!("{revision} root \n"),
        "invalid root 456",
        "00000000-0000-0007-a000-000000000007:0 root 999",
        "torn",
    ] {
        std::fs::write(&journal, format!("{older}\n{tail}")).unwrap();
        let refused = backup(&["--yes"]);
        assert!(!refused.status.success(), "{refused:?}");
        assert!(String::from_utf8_lossy(&refused.stderr).contains("--allow-older-head"));
        assert_eq!(directory_snapshot(&target), before);
    }
    let unconfirmed = backup(&["--allow-older-head"]);
    assert!(!unconfirmed.status.success(), "{unconfirmed:?}");
    assert!(String::from_utf8_lossy(&unconfirmed.stderr).contains("--yes"));
    assert_eq!(directory_snapshot(&target), before);
    let accepted = backup(&["--allow-older-head", "--yes"]);
    assert!(accepted.status.success(), "{accepted:?}");
    let copied = froe::Repository::open(&target).unwrap();
    assert!(copied.node_at_path("/content").unwrap().is_some());
    assert!(copied.node_at_path("/content/added").unwrap().is_none());
}

#[test]
fn parquet_replacement_requires_permission_for_an_unresolved_head_even_with_full() {
    let source = TestDirectory::new("export-rewind-source");
    let parent = TestDirectory::new("export-rewind-target");
    let target = parent.path.join("tables");
    populate(&source.path);
    let journal = source.path.join("journal.log");
    let older = std::fs::read_to_string(&journal).unwrap();
    super::revise(&source.path);
    super::parquet_export(&source.path, &target, &[]);
    let before = directory_snapshot(&target);
    let revision = older.split_whitespace().next().unwrap();
    for tail in [
        &format!("{revision} root 123")[..],
        &format!("{revision} root \n"),
        "invalid root 456",
        "00000000-0000-0007-a000-000000000007:0 root 999",
        "torn",
    ] {
        std::fs::write(&journal, format!("{older}\n{tail}")).unwrap();
        for flags in [&[][..], &["--full"][..]] {
            let refused = Command::new(env!("CARGO_BIN_EXE_froe"))
                .args(["--silent", "export", "--format", "parquet", "--output"])
                .arg(&target)
                .arg(&source.path)
                .args(flags)
                .output()
                .unwrap();
            assert!(!refused.status.success(), "{refused:?}");
            let message = String::from_utf8_lossy(&refused.stderr);
            assert!(
                message.contains("--allow-older-head") && message.contains("warning:"),
                "{message}"
            );
            assert_eq!(directory_snapshot(&target), before);
        }
    }
    let fresh = parent.path.join("fresh");
    let warned = super::parquet_export(&source.path, &fresh, &[]);
    assert!(warned.contains("unparsed journal tail"), "{warned}");
    let refreshed = super::parquet_export(&source.path, &target, &["--allow-older-head"]);
    assert!(refreshed.contains("refreshed"), "{refreshed}");
    for name in ["nodes.parquet", "properties.parquet"] {
        let stamp = |directory: &Path| {
            froe_export::read_export_provenance(&directory.join(name))
                .unwrap()
                .unwrap()
        };
        assert_eq!(stamp(&fresh).revision(), stamp(&target).revision());
    }
}

#[test]
fn partial_parquet_output_requires_permission_before_rebuild() {
    let source = TestDirectory::new("partial-fallback-source");
    let target = TestDirectory::new("partial-fallback-tables");
    populate_with_older_head(&source.path);
    let properties = target.path.join("properties.parquet");
    std::fs::write(&properties, b"previous properties").unwrap();
    let export = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", "export", "--format", "parquet", "--output"])
            .arg(&target.path)
            .arg(&source.path)
            .args(flags)
            .output()
            .unwrap()
    };
    let refused = export(&["--full"]);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--allow-older-head"));
    assert_eq!(std::fs::read(&properties).unwrap(), b"previous properties");
    assert!(!target.path.join("nodes.parquet").exists());
    let accepted = export(&["--full", "--allow-older-head"]);
    assert!(accepted.status.success(), "{accepted:?}");
    assert!(
        froe_export::read_export_provenance(&properties)
            .unwrap()
            .is_some()
    );
}

#[test]
fn backup_and_restore_refuse_unresolved_parent_traversal_without_touching_the_source() {
    let source = TestDirectory::new("copy-parent-traversal");
    populate(&source.path);
    let before = directory_snapshot(&source.path);
    for operation in ["backup", "restore"] {
        let missing = source.path.join(operation);
        let output = Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", operation, "--yes"])
            .arg(&source.path)
            .arg(missing.join(".."))
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(!missing.exists());
        assert_eq!(directory_snapshot(&source.path), before);
    }
}

#[test]
fn backup_and_restore_refuse_relative_descendants_with_or_without_confirmation() {
    let source = TestDirectory::new("copy-relative-descendants");
    populate(&source.path);
    let before = directory_snapshot(&source.path);
    for operation in ["backup", "restore"] {
        for flags in [&[][..], &["--yes"][..]] {
            let output = Command::new(env!("CARGO_BIN_EXE_froe"))
                .current_dir(&source.path)
                .args(["--silent", operation])
                .args(flags)
                .args([".", "data12345a.tar"])
                .output()
                .unwrap();
            assert!(!output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("inside the repository"),
                "{output:?}"
            );
            assert_eq!(directory_snapshot(&source.path), before);
            froe::Repository::open(&source.path).unwrap();
        }
    }
}

#[test]
fn stale_copy_confirmation_cannot_roll_back_a_concurrent_backup() {
    for operation in ["backup", "restore"] {
        for initial in ["absent", "empty", "populated"] {
            let source = TestDirectory::new("pending-copy-source");
            let parent = TestDirectory::new("pending-copy-parent");
            let target = parent.path.join("target");
            populate(&source.path);
            if initial == "empty" {
                std::fs::create_dir(&target).unwrap();
            } else if initial == "populated" {
                froe::backup(&source.path, &target).unwrap();
            }
            let mut pending = pending_copy(operation, &source.path, &target);
            super::revise(&source.path);
            let newer = Command::new(env!("CARGO_BIN_EXE_froe"))
                .args(["--silent", "backup", "--yes"])
                .arg(&source.path)
                .arg(&target)
                .output()
                .unwrap();
            assert!(newer.status.success(), "{newer:?}");
            let before = directory_snapshot(&target);
            pending.send(b"y\n", "confirming the older snapshot");
            let result = pending.finish();
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(!result.status.success(), "{stderr}");
            assert!(stderr.contains("target changed"), "{stderr}");
            assert_eq!(directory_snapshot(&target), before);
            assert!(
                froe::Repository::open(&target)
                    .unwrap()
                    .node_at_path("/content/added")
                    .unwrap()
                    .is_some()
            );
        }
    }
}

fn pending_copy(operation: &str, source: &Path, target: &Path) -> InteractiveCleanup {
    let mut command = Command::new(env!("CARGO_BIN_EXE_froe"));
    command
        .args(["--silent", operation])
        .arg(source)
        .arg(target);
    let mut pending = InteractiveCleanup::spawn_command(command);
    pending.expect_prompt("copy confirmation", &["revision", "Continue?"]);
    pending
}

#[cfg(unix)]
#[test]
fn pending_backup_refuses_a_replacement_directory_with_the_same_head() {
    let source = TestDirectory::new("pending-replacement-source");
    let parent = TestDirectory::new("pending-replacement-parent");
    let target = parent.path.join("target");
    let old = parent.path.join("old");
    populate(&source.path);
    froe::backup(&source.path, &target).unwrap();
    super::revise(&source.path);
    let mut pending = pending_copy("backup", &source.path, &target);
    std::fs::rename(&target, &old).unwrap();
    std::fs::create_dir(&target).unwrap();
    for entry in std::fs::read_dir(&old).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), target.join(entry.file_name())).unwrap();
    }
    let before = directory_snapshot(&target);
    pending.send(b"y\n", "confirming the original target");
    let result = pending.finish();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("target changed"));
    assert_eq!(directory_snapshot(&target), before);
}

#[test]
fn pending_backup_keeps_the_prompted_source_when_only_the_source_advances() {
    let source = TestDirectory::new("pending-pinned-source");
    let parent = TestDirectory::new("pending-pinned-parent");
    let target = parent.path.join("nested/target");
    populate(&source.path);
    let mut pending = pending_copy("backup", &source.path, &target);
    assert!(!target.exists());
    super::revise(&source.path);
    pending.send(b"y\n", "confirming the original source");
    let result = pending.finish();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let backup = froe::Repository::open(&target).unwrap();
    assert!(backup.node_at_path("/content").unwrap().is_some());
    assert!(backup.node_at_path("/content/added").unwrap().is_none());
}

#[test]
fn an_unchanged_backup_reports_verification_without_publishing() {
    let source = TestDirectory::new("backup-repeat-source");
    let target = TestDirectory::new("backup-repeat-target");
    populate(&source.path);
    let backup = || {
        let output = Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["backup", "--yes", "--silent"])
            .arg(&source.path)
            .arg(&target.path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(backup().starts_with("backup complete"));
    let before = directory_snapshot(&target.path);
    assert!(backup().starts_with("backup verified, already current"));
    assert_eq!(directory_snapshot(&target.path), before);
    super::revise(&source.path);
    assert!(backup().starts_with("backup complete"));
    assert_ne!(directory_snapshot(&target.path), before);
}

#[test]
fn diagnostics_report_invalid_and_torn_heads_even_when_silent() {
    let store = TestDirectory::new("diagnostic-rewind");
    let revision = populate_with_older_head(&store.path);
    let run = |name: &str, arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", name])
            .arg(&store.path)
            .args(arguments)
            .output()
            .unwrap()
    };
    for output in [run("check", &[]), run("difference", &["head", "HEAD"])] {
        assert!(output.status.success(), "{output:?}");
        assert_warned(&output, &revision);
        let warnings = String::from_utf8_lossy(&output.stderr);
        assert_eq!(warnings.matches("unparsed journal tail").count(), 1);
        assert_eq!(warnings.matches("skipping 2 newer").count(), 1);
    }
    let history = run("history", &["/content"]);
    assert!(history.status.success());
    let warnings = String::from_utf8_lossy(&history.stderr);
    for message in [
        "invalid journal revision",
        "unparsed journal tail",
        "missing head segment",
    ] {
        assert!(warnings.contains(message), "{warnings}");
    }
    let explicit = run("difference", &["--strict", &revision, &revision]);
    assert!(explicit.status.success());
    assert_eq!(explicit.stderr, b"");
}

#[test]
fn strict_diagnostics_require_a_complete_tip_and_all_paths() {
    let store = TestDirectory::new("strict-diagnostics");
    populate(&store.path);
    let journal = store.path.join("journal.log");
    let first = std::fs::read_to_string(&journal).unwrap();
    let before = first.split_whitespace().next().unwrap();
    super::revise(&store.path);
    let both = std::fs::read_to_string(&journal).unwrap();
    let run = |name: &str, arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .args([name, "--silent"])
            .arg(&store.path)
            .args(arguments)
            .output()
            .unwrap()
    };
    let compare = || run("difference", &["--strict", before, "head"]);
    let valid = compare();
    assert!(valid.status.success());
    assert!(String::from_utf8_lossy(&valid.stdout).contains("/content/added"));
    assert!(
        run("check", &["--strict", "--path", "/content"])
            .status
            .success()
    );
    let mut paths = vec!["--path", "/content", "--path", "/missing"];
    assert!(run("check", &paths).status.success());
    paths.push("--strict");
    assert_eq!(run("check", &paths).status.code(), Some(1));
    for suffix in [
        "torn",
        "bad root 5",
        "00000000-0000-0000-a000-000000000017:0 root 6",
    ] {
        std::fs::write(&journal, format!("{both}{suffix}")).unwrap();
        let checked = run("check", &["--strict"]);
        assert_eq!(checked.status.code(), Some(1), "{checked:?}");
        let refused = compare();
        assert_eq!(refused.status.code(), Some(1), "{refused:?}");
        assert!(refused.stdout.is_empty(), "no partial comparison");
        assert!(String::from_utf8_lossy(&refused.stderr).contains("strict comparison"));
    }
}

#[test]
fn strict_diagnostics_accept_complete_current_and_legacy_tip_lines() {
    let store = TestDirectory::new("strict-complete-fields");
    populate(&store.path);
    let journal = store.path.join("journal.log");
    let original = std::fs::read_to_string(&journal).unwrap();
    let revision = original.split_whitespace().next().unwrap();
    for fields in [" root 42\n", " root 42\r\n\n", " root -1\r", " root\n"] {
        // Older malformed fields do not make the current tip incomplete.
        std::fs::write(&journal, format!("{revision} \n{revision}{fields}")).unwrap();
        for (command, arguments) in [
            ("check", &[][..]),
            ("digest", &[][..]),
            ("difference", &[revision, "head"][..]),
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_froe"))
                .args(["--silent", command, "--strict"])
                .arg(&store.path)
                .args(arguments)
                .output()
                .unwrap();
            assert!(output.status.success(), "{command} {fields:?}: {output:?}");
        }
    }
}

#[test]
fn strict_diagnostics_reject_truncated_and_malformed_fields_even_for_resolvable_head() {
    let store = TestDirectory::new("strict-incomplete-fields");
    let destination = TestDirectory::new("strict-incomplete-fields-digest");
    let digest_path = destination.path.join("before.digest");
    std::fs::write(&digest_path, b"previous digest").unwrap();
    populate(&store.path);
    let journal = store.path.join("journal.log");
    let original = std::fs::read_to_string(&journal).unwrap();
    super::revise(&store.path);
    let latest = std::fs::read_to_string(&journal).unwrap();
    let revision = latest
        .lines()
        .last()
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let run = |command: &str, arguments: &[&str], mode: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["--silent", command])
            .arg(&store.path)
            .args(mode)
            .args(arguments)
            .output()
            .unwrap()
    };
    for fields in [
        " ",
        " \n",
        " ro\n",
        " root",
        " root ",
        " root \n",
        " root 12",
        " root -\n",
        " root 9223372036854775808\n",
        " other 12\n",
    ] {
        std::fs::write(&journal, format!("{original}{revision}{fields}")).unwrap();
        let ordinary = froe::Repository::open(&store.path).unwrap();
        assert_eq!(ordinary.head_journal_entry().revision_text, revision);
        for (command, arguments) in [
            ("check", &[][..]),
            ("digest", &[][..]),
            ("difference", &[revision, "head"][..]),
        ] {
            let output = run(command, arguments, &[]);
            assert!(output.status.success(), "{command} {fields:?}: {output:?}");
            let refused = run(command, arguments, &["--strict"]);
            assert_eq!(
                refused.status.code(),
                Some(1),
                "{command} {fields:?}: {refused:?}"
            );
            assert!(String::from_utf8_lossy(&refused.stderr).contains("complete journal tip"));
            if command != "check" {
                assert!(
                    refused.stdout.is_empty(),
                    "{command} must refuse before rendering"
                );
            }
        }
        let arguments = ["--output", digest_path.to_str().unwrap()];
        for flags in [
            &["--strict", "--expect-head", revision][..],
            &["--expect-head", revision],
        ] {
            let refused = run("digest", &arguments, flags);
            assert_eq!(refused.status.code(), Some(1), "{fields:?}: {refused:?}");
            assert_eq!(std::fs::read(&digest_path).unwrap(), b"previous digest");
            let message = String::from_utf8_lossy(&refused.stderr);
            assert!(
                message.contains("warning: incomplete journal tip"),
                "{message}"
            );
            if !flags.contains(&"--strict") {
                assert!(message.contains("--allow-older-head"), "{message}");
            }
        }
    }
    let fresh = destination.path.join("fresh.digest");
    let created = run("digest", &["--output", fresh.to_str().unwrap()], &[]);
    assert!(created.status.success(), "{created:?}");
    let accepted = run(
        "digest",
        &["--output", digest_path.to_str().unwrap()],
        &["--allow-older-head"],
    );
    assert!(accepted.status.success(), "{accepted:?}");
    assert_eq!(
        std::fs::read(digest_path).unwrap(),
        std::fs::read(fresh).unwrap()
    );
}
