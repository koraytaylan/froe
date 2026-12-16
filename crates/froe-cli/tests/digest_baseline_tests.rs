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
