//! What the command line writes and where: help and version on standard
//! output, errors with their escaping and layout intact.

use super::*;

#[test]
pub(crate) fn interactive_cleanup_prompt_frames_do_not_reuse_earlier_stderr() {
    let first = b"first-prompt-only\nContinue? [y/N] ";
    let second = b"second-prompt-only\nContinue? [y/N] ";
    let mut stderr = first.to_vec();
    stderr.extend_from_slice(second);
    stderr.extend_from_slice(b"after-prompts\n");
    let (prompt_tx, prompt_rx) = std::sync::mpsc::channel();

    let captured = drain_cleanup_stderr(std::io::Cursor::new(&stderr), &prompt_tx);
    drop(prompt_tx);
    let prompts: Vec<_> = prompt_rx.into_iter().collect();

    assert_eq!(captured, stderr, "the complete diagnostic is retained");
    assert_eq!(prompts, [first.as_slice(), second.as_slice()]);
    assert!(
        !prompts[1]
            .windows(b"first-prompt-only".len())
            .any(|window| window == b"first-prompt-only"),
        "the second prompt frame must not reuse first-prompt stderr"
    );
}

#[test]
pub(crate) fn clap_help_and_version_remain_successful_stdout_diagnostics() {
    for flag in ["--help", "--version"] {
        let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
            .arg(flag)
            .output()
            .expect("run clap display diagnostic");

        assert!(run.status.success(), "{flag} must exit successfully");
        assert!(run.stderr.is_empty(), "{flag} must not write stderr");
        assert!(!run.stdout.is_empty(), "{flag} must write stdout");
    }
}

#[test]
pub(crate) fn clap_errors_escape_bidi_values_and_keep_their_multiline_layout() {
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "compact",
            "/not-consulted",
            "--archive-rewrite-policy",
            "bad\u{202e}value",
        ])
        .output()
        .expect("run invalid clap value");

    assert_eq!(run.status.code(), Some(2));
    assert_eq!(run.stdout, b"");
    let stderr = String::from_utf8(run.stderr).expect("clap diagnostic stays UTF-8");
    assert!(!stderr.contains('\u{202e}'), "raw bidi reached stderr");
    assert!(stderr.contains(r"\u{202e}"), "{stderr}");
    assert!(stderr.lines().count() > 2, "layout was flattened: {stderr}");
    assert!(stderr.contains("possible values"), "{stderr}");
}

#[test]
pub(crate) fn destructive_prompt_escapes_hostile_repository_path() {
    // A real store under a hostile name, with a removable journal line so
    // the plan is never empty: the prompt must appear, carry the escaped
    // path, and be cancelled by end-of-file on standard input.
    let parent = TestDirectory::new("hostile-prompt");
    let hostile = parent.path.join("store-\u{1b}]8;;https:-bidi-\u{202e}");
    std::fs::create_dir_all(&hostile).expect("create hostile store directory");
    populate(&hostile);
    std::fs::OpenOptions::new()
        .append(true)
        .open(hostile.join("journal.log"))
        .expect("open journal")
        .write_all(b"parser-skipped-line\n")
        .expect("append removable line");

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("compact")
        .arg(&hostile)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run cancelled compaction prompt");

    assert!(!run.status.success(), "EOF must cancel compaction");
    assert!(!run.stderr.contains(&0x1b), "raw ESC reached stderr");
    let stderr = String::from_utf8(run.stderr).expect("prompt stays UTF-8");
    assert!(!stderr.contains('\u{202e}'), "raw bidi reached stderr");
    assert!(stderr.contains(r"\u{1b}"), "{stderr}");
    assert!(stderr.contains(r"\u{202e}"), "{stderr}");
    assert!(
        stderr.contains("compaction cancelled"),
        "end-of-file must cancel, not error: {stderr}"
    );
}

#[test]
pub(crate) fn checkpoint_prompt_distinguishes_controls_from_literal_escape_text() {
    let directory = TestDirectory::new("checkpoint-prompt-escaping");
    populate(&directory.path);
    let repository = directory.path.to_str().expect("store path");
    let raw = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["checkpoint", "remove", repository, "name-\u{1b}-\u{202e}"])
        .output()
        .expect("run raw-control checkpoint prompt");
    let literal = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["checkpoint", "remove", repository, r"name-\u{1b}-\u{202e}"])
        .output()
        .expect("run literal-escape checkpoint prompt");

    assert!(!raw.status.success());
    assert!(!literal.status.success());
    assert!(!raw.stderr.contains(&0x1b), "raw ESC reached stderr");
    let raw = String::from_utf8(raw.stderr).expect("raw prompt stays UTF-8");
    let literal = String::from_utf8(literal.stderr).expect("literal prompt stays UTF-8");
    assert!(
        raw.contains(r#"checkpoint "name-\u{1b}-\u{202e}""#),
        "{raw}"
    );
    assert!(
        literal.contains(r#"checkpoint "name-\\u{1b}-\\u{202e}""#),
        "{literal}"
    );
    for prompt in [&raw, &literal] {
        assert!(
            prompt.contains("revision ") && prompt.contains("Continue?"),
            "{prompt}"
        );
    }
    assert_ne!(raw, literal);
}

/// `digest --exclude-subtree` names its exclusions in a header and leaves
/// everything else byte-identical to the unexcluded digest — the property
/// the purge's before/after comparison rests on.
#[test]
pub(crate) fn digest_excludes_exactly_the_named_subtree() {
    let directory = TestDirectory::new("digest-exclusion");
    let store = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store).expect("create store directory");
    populate_with_orphaned_history(&store);

    let full = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["digest", store.to_str().expect("path")])
        .output()
        .expect("run the full digest");
    assert!(full.status.success(), "the full digest must succeed");
    let full = String::from_utf8_lossy(&full.stdout).into_owned();

    let excluded_path = "/jcr:system/jcr:versionStorage";
    let excluded = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "digest",
            store.to_str().expect("path"),
            "--exclude-subtree",
            excluded_path,
        ])
        .output()
        .expect("run the excluding digest");
    assert!(
        excluded.status.success(),
        "the excluding digest must succeed"
    );
    let excluded = String::from_utf8_lossy(&excluded.stdout).into_owned();

    assert!(
        excluded.starts_with(&format!("#froe-digest\t3\n#excluded\t{excluded_path}\n")),
        "the exclusion is declared in the output itself:\n{excluded}"
    );
    assert!(
        full.lines().any(|line| line.starts_with(excluded_path)),
        "the fixture puts content under the excluded path:\n{full}"
    );
    assert!(
        !excluded.lines().any(|line| line.starts_with(excluded_path)),
        "no line under the exclusion survives:\n{excluded}"
    );
    let full_outside: Vec<&str> = full
        .lines()
        .filter(|line| !line.starts_with(excluded_path))
        .collect();
    let excluded_outside: Vec<&str> = excluded
        .lines()
        .filter(|line| !line.starts_with("#excluded"))
        .collect();
    assert_eq!(
        full_outside, excluded_outside,
        "outside the exclusion, the digests are byte-identical"
    );
}

/// `digest --exclude-property-prefix` excuses properties by name at every
/// node, declares the exclusion in a header of its own, and says on
/// standard error how much it excused — the flag plan 0007's reindex
/// oracle uses to excuse Oak's randomly named approximate counters.
#[test]
pub(crate) fn digest_excludes_properties_by_prefix_and_says_how_many() {
    let directory = TestDirectory::new("digest-property-exclusion");
    let store = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store).expect("create store directory");
    populate_with_orphaned_history(&store);

    let excluded_prefix = "jcr:versionable";
    let full = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["digest", store.to_str().expect("path")])
        .output()
        .expect("run the full digest");
    assert!(full.status.success(), "the full digest must succeed");
    let full_digest = String::from_utf8_lossy(&full.stdout).into_owned();
    assert!(
        full_digest.contains(excluded_prefix),
        "the fixture has to carry the property being excused:\n{full_digest}"
    );
    assert!(
        !String::from_utf8_lossy(&full.stderr).contains("excluded by name"),
        "a digest with no exclusion says nothing about one"
    );

    let excluded = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "digest",
            store.to_str().expect("path"),
            "--exclude-property-prefix",
            excluded_prefix,
        ])
        .output()
        .expect("run the excluding digest");
    assert!(
        excluded.status.success(),
        "the excluding digest must succeed"
    );
    let excluded_digest = String::from_utf8_lossy(&excluded.stdout).into_owned();
    let report = String::from_utf8_lossy(&excluded.stderr).into_owned();

    assert!(
        excluded_digest.starts_with(&format!(
            "#froe-digest\t3\n#excluded-properties\t{excluded_prefix}\n"
        )),
        "the exclusion is declared in the output itself:\n{excluded_digest}"
    );
    assert!(
        excluded_digest
            .lines()
            .skip(2)
            .all(|line| !line.contains(excluded_prefix)),
        "no property under the exclusion survives:\n{excluded_digest}"
    );
    assert!(
        report.contains("1 properties were excluded by name"),
        "the summary says how much was excused:\n{report}"
    );

    // Everything the exclusion does not name is untouched, and the node
    // itself still has a line — an excused property is not an excused node.
    assert_eq!(
        full_digest.lines().count(),
        excluded_digest.lines().count() - 1,
        "the header is the only line the exclusion adds or removes"
    );
}

#[test]
pub(crate) fn digest_refuses_output_inside_repository_without_touching_journal() {
    let directory = TestDirectory::new("digest-inside-repo");
    let store = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store).expect("create store directory");
    populate(&store);

    let journal = store.join("journal.log");
    let before = std::fs::read(&journal).expect("read journal before");

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "digest",
            store.to_str().expect("store path"),
            "--output",
            journal.to_str().expect("journal path"),
        ])
        .output()
        .expect("run digest with output inside repo");

    assert_eq!(
        run.status.code(),
        Some(1),
        "expected exit 1, stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        std::fs::read(&journal).expect("read journal after"),
        before,
        "journal.log must remain untouched"
    );
}

#[cfg(unix)]
#[test]
pub(crate) fn digest_refuses_existing_symlink_output() {
    let directory = TestDirectory::new("digest-symlink");
    let store = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store).expect("create store directory");
    populate(&store);

    let target = directory.path.join("protected.txt");
    std::fs::write(&target, b"keep-me").expect("write target");
    let link = directory.path.join("digest.link");
    std::os::unix::fs::symlink(&target, &link).expect("create symlink");

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "digest",
            store.to_str().expect("store path"),
            "--output",
            link.to_str().expect("link path"),
        ])
        .output()
        .expect("run digest with symlink output");

    assert_eq!(
        run.status.code(),
        Some(1),
        "expected exit 1, stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        std::fs::read(&target).expect("read target"),
        b"keep-me",
        "symlink target must remain untouched"
    );
}

#[test]
pub(crate) fn difference_renders_root_property_without_double_slash() {
    use froe::content::property::PropertyType;
    use froe::writer::record_writer::{PropertyToWrite, PropertyValuesToWrite};

    let directory = TestDirectory::new("diff-root-prop");
    let store_path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&store_path).expect("create store directory");

    let rev1 = {
        let store = WritableRepository::open(&store_path).expect("open store");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let root = writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
            .expect("root 1");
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
            .expect("super root 1");
        writer.finish().expect("finish 1");
        let prev = store.head();
        assert!(store.compare_and_set_head(prev, super_root));
        store.close().expect("close 1");
        format!("{}:{}", super_root.segment, super_root.record_number as i32)
    };

    let rev2 = {
        let store = WritableRepository::open(&store_path).expect("open store");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let title = writer.write_string("hello").expect("title");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Zero,
                &[PropertyToWrite {
                    name: "title".to_owned(),
                    property_type: PropertyType::String,
                    values: PropertyValuesToWrite::Single(title),
                }],
            )
            .expect("root 2");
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
            .expect("super root 2");
        writer.finish().expect("finish 2");
        let prev = store.head();
        assert!(store.compare_and_set_head(prev, super_root));
        store.close().expect("close 2");
        format!("{}:{}", super_root.segment, super_root.record_number as i32)
    };

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args([
            "difference",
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
    let stdout = String::from_utf8(run.stdout).expect("utf8 stdout");
    assert!(
        stdout.contains("  + /title = \"hello\""),
        "expected single slash on root property diff, got:\n{stdout}"
    );
    assert!(
        !stdout.contains("//title"),
        "must not emit //title, got:\n{stdout}"
    );
}

#[test]
pub(crate) fn summary_sanitizes_hostile_repository_path() {
    let parent = TestDirectory::new("summary-sanitize");
    let hostile = parent.path.join("store-\u{1b}-\u{202e}");
    std::fs::create_dir_all(&hostile).expect("create hostile store");
    populate(&hostile);

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["summary", hostile.to_str().expect("hostile path")])
        .output()
        .expect("run summary");

    assert!(
        run.status.success(),
        "summary failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(!run.stdout.contains(&0x1b), "raw ESC reached stdout");
    let stdout = String::from_utf8(run.stdout).expect("utf8 stdout");
    assert!(!stdout.contains('\u{202e}'), "raw bidi reached stdout");
    assert!(stdout.contains(r"\u{1b}"), "{stdout}");
    assert!(stdout.contains(r"\u{202e}"), "{stdout}");
}

#[test]
pub(crate) fn mixed_command_groups_identify_offline_writes() {
    for args in [vec!["--help"], vec!["index", "--help"]] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
            .args(&args)
            .output()
            .unwrap();
        assert!(output.status.success());
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(
            help.contains("Reindex and import modify a stopped repository"),
            "{help}"
        );
        if args.len() == 1 {
            assert!(help.contains("apply, set, remove, move, copy"), "{help}");
            assert!(
                help.contains("list is read-only; the rest modify"),
                "{help}"
            );
            assert!(
                help.contains("Stop the target before backup or restore"),
                "{help}"
            );
        }
    }
}
