//! Binary preconditions see the same bytes before and after publication.
use super::{edit_store, froe, head};

#[test]
fn binary_tests_compare_bytes_across_sources_and_saves() {
    let (directory, store) = edit_store("test-binary-sources");
    let batch = directory.path.join("edit.jsonl");
    let source = directory.path.join("other.bin");
    std::fs::write(&source, b"abc").unwrap();
    std::fs::write(directory.path.join("first.bin"), b"abc").unwrap();
    let set = r#"{"op":"set","path":"/content/page","property":"asset","value":{"type":"Binary","value":{"file":"first.bin"}}}"#;
    let check_file = r#"{"op":"test","path":"/content/page","property":"asset","equals":{"type":"Binary","value":{"file":"other.bin"}}}"#;
    let check_bytes = r#"{"op":"test","path":"/content/page","property":"asset","equals":{"type":"Binary","value":{"base64":"YWJj"}}}"#;
    let run = |text: &str| {
        std::fs::write(&batch, text).unwrap();
        froe(
            &[
                "apply",
                batch.to_str().unwrap(),
                "--yes",
                "--output",
                "json",
            ],
            &store,
            None,
        )
    };
    let create = run(&format!("{set}\n{check_file}\n{check_bytes}"));
    assert!(create.success, "{}", create.stderr);
    let original = head(&store);
    let checked = run(&format!("{check_file}\n{check_bytes}"));
    assert!(checked.success, "{}", checked.stderr);
    assert!(checked.stdout.contains(r#""would_write_storage":false"#));

    let descriptor = froe(&["get", "/content/page/@asset"], &store, None);
    assert!(descriptor.success, "{}", descriptor.stderr);
    let test_record = format!(
        r#"{{"op":"test","path":"/content/page","property":"asset","equals":{}}}"#,
        descriptor.stdout.trim()
    );
    assert!(run(&test_record).success);
    let invalid = run(&test_record.replace(r#""length":3"#, r#""length":4"#));
    assert!(!invalid.success, "{}", invalid.stdout);
    assert!(invalid.stderr.contains("3 bytes"), "{}", invalid.stderr);

    std::fs::write(&source, b"abd").unwrap();
    let fail = run(&format!(
        r#"{{"op":"remove-node","path":"/content/other"}}
{check_file}"#
    ));
    assert!(!fail.success);
    assert!(
        fail.stderr.contains("operation 2") && fail.stderr.contains("different value"),
        "{}",
        fail.stderr
    );
    assert!(!fail.stderr.contains("abc") && !fail.stderr.contains("abd"));
    let invalid_source = run(&check_file.replace("other.bin", "."));
    assert!(
        !invalid_source.success && invalid_source.stderr.contains("regular file"),
        "{}",
        invalid_source.stderr
    );
    assert_eq!(head(&store), original);
}

#[test]
fn binary_tests_respect_order_and_arity() {
    let (_directory, store) = edit_store("test-binary-array");
    let set = r#"{"op":"set","path":"/content/page","property":"assets","value":{"type":"Binary","values":[{"base64":"YWJj"},{"base64":"ZGVm"}]}}"#;
    let created = froe(&["apply", "-", "--yes"], &store, Some(set));
    assert!(created.success, "{}", created.stderr);
    let check = |values: &str| {
        let test = format!(
            r#"{{"op":"test","path":"/content/page","property":"assets","equals":{{"type":"Binary",{values}}}}}"#
        );
        froe(&["apply", "-", "--dry-run"], &store, Some(&test))
    };
    let ordered = check(r#""values":[{"base64":"YWJj"},{"base64":"ZGVm"}]"#);
    assert!(ordered.success, "{}", ordered.stderr);
    assert!(!check(r#""values":[{"base64":"ZGVm"},{"base64":"YWJj"}]"#).success);
    assert!(!check(r#""values":[{"base64":"YWJj"}]"#).success);
    assert!(!check(r#""value":{"base64":"YWJj"}"#).success);
}

#[test]
fn external_binary_tests_require_content_only_when_identity_is_insufficient() {
    let (directory, store) = edit_store("test-binary-external");
    let data = directory.path.join("data");
    std::fs::create_dir(&data).unwrap();
    let data = data.to_str().unwrap();
    let asset = directory.path.join("asset.bin");
    let batch = directory.path.join("test.jsonl");
    std::fs::write(&asset, vec![37; 20_000]).unwrap();
    let set = froe(
        &[
            "set",
            "/content/page",
            "asset",
            asset.to_str().unwrap(),
            "--type",
            "Binary",
            "--data-store",
            data,
            "--yes",
        ],
        &store,
        None,
    );
    assert!(set.success, "{}", set.stderr);
    let original = head(&store);
    let descriptor = froe(&["get", "/content/page/@asset"], &store, None);
    assert!(descriptor.success && descriptor.stdout.contains("external"));
    let test = format!(
        r#"{{"op":"test","path":"/content/page","property":"asset","equals":{}}}"#,
        descriptor.stdout.trim()
    );
    let same_id = froe(&["apply", "-", "--yes"], &store, Some(&test));
    assert!(same_id.success, "{}", same_id.stderr);

    std::fs::write(&batch, r#"{"op":"test","path":"/content/page","property":"asset","equals":{"type":"Binary","value":{"file":"asset.bin"}}}"#).unwrap();
    let batch = batch.to_str().unwrap();
    let unknown = froe(&["apply", batch, "--yes"], &store, None);
    assert!(
        !unknown.success && unknown.stderr.contains("--data-store"),
        "{}",
        unknown.stderr
    );
    let check = || {
        froe(
            &[
                "apply",
                batch,
                "--yes",
                "--data-store",
                data,
                "--output",
                "json",
            ],
            &store,
            None,
        )
    };
    let equal = check();
    assert!(equal.success, "{}", equal.stderr);
    assert!(
        equal.stdout.contains(r#""created_binaries":[]"#)
            && equal.stdout.contains(r#""would_write_storage":false"#)
    );
    std::fs::write(&asset, vec![38; 20_000]).unwrap();
    let unequal = check();
    assert!(
        !unequal.success && unequal.stderr.contains("different value"),
        "{}",
        unequal.stderr
    );
    assert_eq!(head(&store), original);
}
