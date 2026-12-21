//! CLI regression tests for streaming `froe difference` output.

#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;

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
            "froe-cli-difference-streaming-{name}-{}",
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

#[cfg(unix)]
fn closed_pipe_stdout() -> std::process::Stdio {
    let (read_end, write_end) = std::io::pipe().expect("create closed-stdout test pipe");
    drop(read_end);
    std::process::Stdio::from(write_end)
}

fn commit_revision(
    store_path: &std::path::Path,
    child_name: &str,
    shared_properties: &[(&str, PropertyType, &str)],
) -> String {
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
    format!("{}:{}", super_root.segment, super_root.record_number as i32)
}

fn write_two_revisions(store_path: &std::path::Path) -> (String, String) {
    let rev1 = commit_revision(
        store_path,
        "removed",
        &[
            ("removed", PropertyType::String, "old"),
            ("changed", PropertyType::String, "v1"),
            ("retyped", PropertyType::String, "1"),
        ],
    );
    let rev2 = commit_revision(
        store_path,
        "added",
        &[
            ("added", PropertyType::String, "new"),
            ("changed", PropertyType::String, "v2"),
            ("retyped", PropertyType::Long, "1"),
        ],
    );
    (rev1, rev2)
}

#[test]
fn difference_prints_no_differences_for_identical_revisions() {
    let directory = TestDirectory::new("empty");
    let store_path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store_path).expect("create store directory");
    let (rev1, _) = write_two_revisions(&store_path);

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "difference",
            "--silent",
            store_path.to_str().expect("store path"),
            &rev1,
            &rev1,
        ])
        .output()
        .expect("run difference");
    assert!(
        run.status.success(),
        "difference failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8(run.stdout).expect("utf8"),
        "no differences\n"
    );
}

#[test]
fn difference_rejects_content_node_records_as_revisions() {
    let directory = TestDirectory::new("content-record");
    let store_path = directory.path.join("segmentstore");
    let (rev1, rev2) = write_two_revisions(&store_path);

    let history = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["history", "--silent"])
        .arg(&store_path)
        .arg("/")
        .output()
        .expect("run history");
    assert!(history.status.success());
    let stdout = String::from_utf8(history.stdout).expect("utf8 history");
    let row: Vec<_> = stdout
        .lines()
        .next()
        .expect("history row")
        .split_whitespace()
        .collect();
    assert_eq!(row.len(), 3);
    assert_eq!(row[1], rev2);
    let content_record = row[2];

    for revisions in [
        [rev1.as_str(), content_record],
        [content_record, rev2.as_str()],
        [content_record, content_record],
    ] {
        for path in ["/", "/missing"] {
            let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
                .args(["difference", "--silent"])
                .arg(&store_path)
                .args(revisions)
                .args(["--path", path])
                .output()
                .expect("run difference");
            assert!(!run.status.success());
            assert_eq!(run.stdout, b"");
            let error = String::from_utf8(run.stderr).expect("utf8 stderr");
            assert!(error.contains("super-root record identifier"), "{error}");
        }
    }
}

#[test]
fn difference_accepts_missing_paths_under_valid_revisions() {
    let directory = TestDirectory::new("missing-paths");
    let store_path = directory.path.join("segmentstore");
    let (rev1, rev2) = write_two_revisions(&store_path);

    for (path, expected) in [
        ("/added", "+ /added\n"),
        ("/removed", "- /removed\n"),
        ("/missing", "no differences\n"),
    ] {
        let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(["difference", "--silent"])
            .arg(&store_path)
            .args([&rev1, &rev2])
            .args(["--path", path])
            .output()
            .expect("run difference");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).expect("utf8"), expected);
    }
}

#[test]
fn difference_streams_node_and_property_changes() {
    let directory = TestDirectory::new("changes");
    let store_path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store_path).expect("create store directory");
    let (rev1, rev2) = write_two_revisions(&store_path);

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "difference",
            "--silent",
            store_path.to_str().expect("store path"),
            &rev1,
            &rev2,
        ])
        .output()
        .expect("run difference");
    assert!(
        run.status.success(),
        "difference failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8(run.stdout).expect("utf8");
    assert!(stdout.contains("+ /added\n"), "missing + /added:\n{stdout}");
    assert!(
        stdout.contains("- /removed\n"),
        "missing - /removed:\n{stdout}"
    );
    assert!(
        stdout.contains("  + /shared/added = \"new\"\n"),
        "missing added property:\n{stdout}"
    );
    assert!(
        stdout.contains("  - /shared/removed = \"old\"\n"),
        "missing removed property:\n{stdout}"
    );
    assert!(
        stdout.contains("  ^ /shared/changed\n      - \"v1\"\n      + \"v2\"\n"),
        "missing changed property:\n{stdout}"
    );
    assert!(
        stdout.contains("  ^ /shared/retyped\n      - String \"1\"\n      + Long 1\n"),
        "missing type-changed property:\n{stdout}"
    );
}

#[cfg(unix)]
#[test]
fn difference_handles_closed_stdout_pipe_cleanly() {
    let directory = TestDirectory::new("closed-pipe");
    let store_path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store_path).expect("create store directory");
    let (rev1, rev2) = write_two_revisions(&store_path);

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "difference",
            "--silent",
            store_path.to_str().expect("store path"),
            &rev1,
            &rev2,
        ])
        .stdout(closed_pipe_stdout())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("run difference with preclosed stdout");
    assert_eq!(
        run.status.signal(),
        Some(libc::SIGPIPE),
        "difference must terminate via SIGPIPE on closed pipe; status {:?}, stderr {}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stderr, b"");
}

#[test]
fn missing_head_warnings_identify_the_fallback_and_skipped_history() {
    use std::io::Write;

    let directory = TestDirectory::new("missing-head");
    let store_path = directory.path.join("segmentstore");
    let (previous, newest) = write_two_revisions(&store_path);
    let mut journal = std::fs::OpenOptions::new()
        .append(true)
        .open(store_path.join("journal.log"))
        .expect("open journal");
    writeln!(
        journal,
        "00000000-0000-0000-a000-000000000003:0 root 1700000000001"
    )
    .expect("append missing head");
    drop(journal);

    let run = |command: &str, arguments: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
            .args([command, "--silent"])
            .arg(&store_path)
            .args(arguments)
            .output()
            .expect("run inspection")
    };
    for revisions in [[previous.as_str(), "head"], ["head", "HEAD"]] {
        let difference = run("difference", &revisions);
        assert!(difference.status.success());
        assert_eq!(
            String::from_utf8(difference.stderr).expect("stderr"),
            format!(
                "froe: warning: head resolved to {newest} after skipping 1 journal revision with a missing head segment\n"
            )
        );
    }
    let explicit = run("difference", &[&previous, &newest]);
    assert!(explicit.status.success());
    assert_eq!(explicit.stderr, b"");

    let history = run("history", &["/"]);
    assert!(history.status.success());
    assert_eq!(
        history.stderr,
        b"froe: warning: history skipped 1 journal revision with a missing head segment\n"
    );
}
