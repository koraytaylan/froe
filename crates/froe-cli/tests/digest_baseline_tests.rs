//! CLI regression tests for streaming `froe digest --baseline`.

use froe::PropertyType;
use froe::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
};
use froe::writer::store_writer::WritableRepository;

struct TestDirectory {
    path: std::path::PathBuf,
}

impl TestDirectory {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "froe-cli-digest-baseline-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test directory");
        Self { path }
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn commit_revision(
    store_path: &std::path::Path,
    child_name: &str,
    shared_properties: &[(&str, PropertyType, &str)],
) {
    let store = WritableRepository::open(store_path).expect("open store");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);

    let child = writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
        .expect("child");
    let mut properties = Vec::with_capacity(shared_properties.len());
    for &(name, property_type, value) in shared_properties {
        let value_id = writer.write_string(value).expect("property value");
        properties.push(PropertyToWrite {
            name: name.to_owned(),
            property_type,
            values: PropertyValuesToWrite::Single(value_id),
        });
    }
    sort_properties_for_template(&mut properties);
    let shared = writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &properties)
        .expect("shared");

    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::Many(vec![
                (child_name.to_owned(), child),
                ("shared".to_owned(), shared),
            ]),
            &[],
        )
        .expect("root");
    let super_root = writer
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
    let prev = store.head();
    assert!(store.compare_and_set_head(prev, super_root));
    store.close().expect("close");
}

#[test]
fn digest_baseline_reports_identical_and_differing_outputs_via_stdout_and_file() {
    let directory = TestDirectory::new("compare");
    let store_path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store_path).expect("create store directory");

    commit_revision(
        &store_path,
        "before_only",
        &[("key", PropertyType::String, "part=String:end")],
    );

    let baseline_path = directory.path.join("before.digest");
    let initial = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "digest",
            store_path.to_str().expect("store path"),
            "--output",
            baseline_path.to_str().expect("baseline path"),
        ])
        .output()
        .expect("take baseline digest");
    assert!(
        initial.status.success(),
        "initial digest failed: {}",
        String::from_utf8_lossy(&initial.stderr)
    );

    // Same store state against baseline via stdout: exit 0 and identical message.
    let same = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "digest",
            store_path.to_str().expect("store path"),
            "--baseline",
            baseline_path.to_str().expect("baseline path"),
        ])
        .output()
        .expect("compare unchanged store");
    assert!(
        same.status.success(),
        "unchanged baseline comparison failed: {}",
        String::from_utf8_lossy(&same.stderr)
    );
    assert_eq!(
        same.stdout,
        std::fs::read(&baseline_path).expect("read baseline"),
        "stdout digest must match baseline bytes"
    );
    let same_stderr = String::from_utf8_lossy(&same.stderr);
    assert!(
        same_stderr.contains("content is identical to the baseline"),
        "missing identical report:\n{same_stderr}"
    );
    assert!(
        String::from_utf8_lossy(&same.stdout).contains("\n/shared\tkey=String:part=String:end\n")
    );

    // These property spellings collided in format 2.
    commit_revision(
        &store_path,
        "after_only",
        &[("key=String:part", PropertyType::String, "end")],
    );
    let after_path = directory.path.join("after.digest");
    std::fs::write(&after_path, b"previous digest").unwrap();
    let diff = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "digest",
            store_path.to_str().expect("store path"),
            "--baseline",
            baseline_path.to_str().expect("baseline path"),
            "--output",
            after_path.to_str().expect("after path"),
        ])
        .output()
        .expect("compare changed store");
    assert!(
        !diff.status.success(),
        "differing baseline comparison must exit non-zero"
    );
    assert!(diff.stdout.is_empty(), "--output must keep stdout empty");
    let after_text = std::fs::read_to_string(&after_path).expect("read after digest");
    assert!(after_text.contains("/after_only\n"), "{after_text}");
    assert!(
        after_text.contains("\n/shared\tkey\\u003dString:part=String:end\n"),
        "{after_text}"
    );

    let diff_stderr = String::from_utf8_lossy(&diff.stderr);
    assert!(
        diff_stderr.contains("content differs from the baseline: 1 changed, 1 removed, 1 added"),
        "unexpected diff summary:\n{diff_stderr}"
    );
    assert!(diff_stderr.contains("  changed /shared\n"), "{diff_stderr}");
    assert!(
        diff_stderr.contains("  removed /before_only\n"),
        "{diff_stderr}"
    );
    assert!(
        diff_stderr.contains("  added /after_only\n"),
        "{diff_stderr}"
    );
}

#[test]
fn the_cli_refuses_a_format_2_baseline_before_writing_output() {
    let directory = TestDirectory::new("format");
    let store = directory.path.join("store");
    std::fs::create_dir(&store).unwrap();
    commit_revision(&store, "existing", &[]);
    let baseline = directory.path.join("before");
    std::fs::write(
        &baseline,
        b"#froe-digest\t2\n/\n/existing\n/shared\n#super-root\n",
    )
    .unwrap();

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("digest")
        .arg(&store)
        .arg("--baseline")
        .arg(&baseline)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(
        result.stdout.is_empty(),
        "unexpected digest output: {:?}",
        result.stdout
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("expected a format 3 baseline. Regenerate it from the original store."),
        "{stderr}"
    );
}

#[test]
fn a_comparison_never_replaces_its_baseline_or_a_hard_link() {
    let directory = TestDirectory::new("alias");
    let store = directory.path.join("store");
    std::fs::create_dir(&store).unwrap();
    commit_revision(&store, "new", &[]);
    let baseline = directory.path.join("before");
    let alias = directory.path.join("alias");
    let original = b"#froe-digest\t3\n/\n/old\n#super-root\n";
    std::fs::write(&baseline, original).unwrap();
    std::fs::hard_link(&baseline, &alias).unwrap();
    for path in [&baseline, &alias] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
            .arg("digest")
            .arg(&store)
            .arg("--baseline")
            .arg(&baseline)
            .arg("--output")
            .arg(path)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("same file"));
        assert_eq!(std::fs::read(path).unwrap(), original);
        assert_eq!(std::fs::read(&baseline).unwrap(), original);
    }
}

#[test]
fn the_cli_counts_all_changes_and_limits_examples_per_category() {
    use std::fmt::Write as _;
    let directory = TestDirectory::new("bounded");
    let store = directory.path.join("store");
    std::fs::create_dir(&store).unwrap();
    commit_revision(&store, "new", &[]);
    let baseline = directory.path.join("before");
    let mut rows = String::from("#froe-digest\t3\n/\n");
    for item in 0..1000 {
        writeln!(rows, "/old{item:03}\ttitle=String:removed").unwrap();
    }
    rows.push_str("/shared\n#super-root\n");
    std::fs::write(&baseline, rows).unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("digest")
        .arg(&store)
        .arg("--baseline")
        .arg(&baseline)
        .output()
        .unwrap();
    assert!(!result.status.success());
    let report = String::from_utf8(result.stderr).unwrap();
    assert!(
        report.contains("0 changed, 1000 removed, 1 added"),
        "{report}"
    );
    assert_eq!(report.matches("  removed /old").count(), 20);
    assert!(report.contains("... and 980 more removed"));
    assert!(report.contains("  added /new"));
}

#[test]
fn missing_newest_archive_cannot_pass_strict_comparison_or_replace_an_existing_digest() {
    use std::fs;
    use std::process::Command;

    let directory = TestDirectory::new("missing-archive");
    let store = directory.path.join("store");
    fs::create_dir(&store).unwrap();
    let digest = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_froe"))
            .current_dir(&directory.path)
            .args(["--silent", "digest", "store"])
            .args(flags)
            .output()
            .unwrap()
    };
    commit_revision(&store, "before", &[]);
    let older = froe::Repository::open(&store)
        .unwrap()
        .head_record_identifier();
    let pinned = digest(&[
        "--strict",
        "--expect-head",
        &older.to_string(),
        "--output",
        "before",
    ]);
    assert!(pinned.status.success(), "{pinned:?}");
    commit_revision(&store, "after", &[]);
    let repository = froe::Repository::open(&store).unwrap();
    let newest = repository.head_record_identifier();
    let archive = repository
        .archives()
        .iter()
        .find(|archive| archive.contains_segment(newest.segment))
        .unwrap()
        .file_name();
    let archive = store.join(archive);
    drop(repository);

    let mismatch = digest(&["--expect-head", &older.to_string()]);
    assert!(!mismatch.status.success());
    assert_eq!(mismatch.stdout, b"");
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("--expect-head"));
    assert!(digest(&["--output", "after"]).status.success());
    let after = directory.path.join("after");
    let newer_digest = fs::read(&after).unwrap();
    fs::remove_file(archive).unwrap();

    let comparison = digest(&["--baseline", "before"]);
    assert!(comparison.status.success(), "{comparison:?}");
    let report = String::from_utf8(comparison.stderr).unwrap();
    assert!(report.contains("warning: using older head") && report.contains("identical"));
    let newest = newest.to_string();
    for flags in [
        &["--baseline", "before", "--strict"][..],
        &["--baseline", "before", "--expect-head", &newest],
        &["--output", "fresh", "--strict"],
    ] {
        let refusal = digest(flags);
        assert!(!refusal.status.success(), "{refusal:?}");
        assert_eq!(refusal.stdout, b"");
        assert!(!String::from_utf8_lossy(&refusal.stderr).contains("identical"));
        assert!(!directory.path.join("fresh").exists());
    }

    let refused = digest(&[
        "--output",
        "after",
        "--baseline",
        "before",
        "--expect-head",
        &older.to_string(),
    ]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--allow-older-head"));
    assert_eq!(fs::read(&after).unwrap(), newer_digest);
    assert!(digest(&["--output", "fresh"]).status.success());
    let accepted = digest(&[
        "--output",
        "after",
        "--allow-older-head",
        "--baseline",
        "before",
    ]);
    assert!(accepted.status.success(), "{accepted:?}");
    assert_eq!(fs::read(&after).unwrap(), comparison.stdout);
    assert_eq!(
        fs::read(directory.path.join("fresh")).unwrap(),
        comparison.stdout
    );
}

#[test]
fn a_torn_tail_requires_strict_refusal_even_when_the_record_matches() {
    use std::io::Write as _;
    let directory = TestDirectory::new("torn");
    let store = directory.path.join("store");
    std::fs::create_dir(&store).unwrap();
    commit_revision(&store, "before", &[]);
    let expected = froe::Repository::open(&store)
        .unwrap()
        .head_record_identifier();
    std::fs::OpenOptions::new()
        .append(true)
        .open(store.join("journal.log"))
        .unwrap()
        .write_all(b"torn")
        .unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("digest")
        .arg(&store)
        .args(["--strict", "--expect-head", &expected.to_string()])
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"");
    assert!(String::from_utf8_lossy(&result.stderr).contains("unparsed journal tail"));
}

#[test]
fn empty_exclusions_cannot_hide_all_changes_or_replace_output() {
    let directory = TestDirectory::new("empty-exclusions");
    let store = directory.path.join("store");
    std::fs::create_dir(&store).unwrap();
    commit_revision(
        &store,
        "new",
        &[("title", PropertyType::String, "new title")],
    );
    let output = directory.path.join("digest");
    std::fs::write(&output, b"preserve").unwrap();
    for flag in ["--exclude-subtree", "--exclude-property-prefix"] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
            .arg("digest")
            .arg(&store)
            .args(["--strict", flag, "/missing", flag, "", "--output"])
            .arg(&output)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains(flag));
        assert_eq!(result.stdout, b"");
        assert_eq!(std::fs::read(&output).unwrap(), b"preserve");
    }
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("digest")
        .arg(&store)
        .args(["--strict", "--exclude-subtree", "/"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        result.stdout,
        b"#froe-digest\t3\n#excluded\t/\n#super-root\n"
    );
}

#[test]
fn internal_digest_failures_preserve_existing_output_with_or_without_comparison() {
    let directory = TestDirectory::new("dirty");
    let store = directory.path.join("store");
    let baseline = directory.path.join("clean.digest");
    let output = directory.path.join("rolling.digest");
    let diagnostic = directory.path.join("diagnostic.digest");
    WritableRepository::open(&store).unwrap().close().unwrap();
    let digest = |path: &std::path::Path, compare: bool| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_froe"));
        command
            .arg("digest")
            .arg(&store)
            .arg("--strict")
            .arg("--output")
            .arg(path);
        if compare {
            command.arg("--baseline").arg(&baseline);
        }
        command.output().unwrap()
    };
    assert!(digest(&baseline, false).status.success());
    let clean = std::fs::read(&baseline).unwrap();
    std::fs::write(&output, &clean).unwrap();

    let writer = WritableRepository::open(&store).unwrap();
    let mut records = writer.record_writer(writer.writing_generation().unwrap());
    let missing = "01234567-89ab-4def-8123-456789abcdef";
    let reference = records.write_string(missing).unwrap();
    let lane = records
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::Zero,
            &[PropertyToWrite {
                name: "async".into(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(reference),
            }],
        )
        .unwrap();
    let root = records
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: ":async".into(),
                node: lane,
            },
            &[],
        )
        .unwrap();
    records.finish().unwrap();
    froe::writer::commit::replace_content_root(&writer, root).unwrap();
    writer.close().unwrap();

    for compare in [false, true] {
        let result = digest(&output, compare);
        let message = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "{message}");
        assert!(
            message.contains(missing) && message.contains("Preserved"),
            "{message}"
        );
        assert_eq!(std::fs::read(&output).unwrap(), clean);
        assert_eq!(std::fs::read(&baseline).unwrap(), clean);
    }
    assert_eq!(digest(&diagnostic, false).status.code(), Some(1));
    assert!(
        std::fs::read_to_string(diagnostic)
            .unwrap()
            .contains(missing)
    );
    assert_eq!(std::fs::read_dir(&directory.path).unwrap().count(), 4);
}
