//! The reviewed input and the resolved changes must survive confirmation.
use super::{edit_store, froe, head};

fn plan_id(text: &str) -> &str {
    let id = text
        .split_once(r#""plan_id":""#)
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert_eq!(id.len(), 64);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    id
}

#[test]
fn previews_distinguish_changes_and_keep_values_private_by_default() {
    let (_directory, store) = edit_store("review-properties");
    let preview = |args: &[&str]| {
        let run = froe(
            &[args, &["--dry-run", "--output", "json"]].concat(),
            &store,
            None,
        );
        assert!(run.success, "{}", run.stderr);
        run.stdout
    };
    let title = ["set", "/content/page", "jcr:title", "Welcome"];
    let set = preview(&title);
    assert!(set.contains(r#""property_changes":[{"path":"/content/page","property":"jcr:title","before":{"type":"String","multiple":false,"count":1},"after":{"type":"String","multiple":false,"count":1}}"#), "{set}");
    assert!(!set.contains("Welcome") && !set.contains("Home"));
    let shown = preview(&[title.as_slice(), &["--show-values"]].concat());
    assert!(shown.contains(r#""value":"Welcome""#) && shown.contains(r#""value":"Home""#));
    assert_eq!(plan_id(&set), plan_id(&shown));
    let remove = ["remove", "/content/page", "--property", "tags"];
    let removed = preview(&remove);
    assert!(removed.contains(
        r#""property":"tags","before":{"type":"String","multiple":true,"count":2},"after":null"#
    ));
    assert_ne!(plan_id(&set), plan_id(&removed));
    let cancel = froe(
        &[remove.as_slice(), &["--output", "json"]].concat(),
        &store,
        Some("no\n"),
    );
    assert!(!cancel.success && cancel.stdout.is_empty());
    assert!(
        cancel.stderr.contains("- tags  String[2]"),
        "{}",
        cancel.stderr
    );
}

#[test]
fn guard_checks_intent_options_and_head_before_publication() {
    let (_directory, store) = edit_store("review-guard");
    let original = head(&store);
    let set = ["set", "/content/page", "jcr:title", "Welcome"];
    let plan = froe(
        &[set.as_slice(), &["--dry-run", "--output", "json"]].concat(),
        &store,
        None,
    );
    let id = plan_id(&plan.stdout);
    let apply = |args: &[&str]| {
        froe(
            &[args, &["--expect-plan", id, "--yes"]].concat(),
            &store,
            None,
        )
    };
    for args in [
        &["remove", "/content/page", "--property", "tags"][..],
        &["set", "/content/page", "jcr:title", "Other"],
        &[
            "set",
            "/content/page",
            "jcr:title",
            "Welcome",
            "--user",
            "someone",
        ],
        &[
            "set",
            "/content/page",
            "jcr:title",
            "Welcome",
            "--no-auto-version",
        ],
    ] {
        let refused = apply(args);
        assert!(
            !refused.success && refused.stderr.contains("--expect-plan"),
            "{}",
            refused.stderr
        );
        assert_eq!(original, head(&store));
    }
    let accepted = apply(&set);
    assert!(accepted.success, "{}", accepted.stderr);
    assert_ne!(original, head(&store));
    // Even a resulting no-op must check the starting revision.
    assert!(!apply(&set).success);
}

#[test]
fn guard_binds_file_bytes_without_printing_them() {
    let (directory, store) = edit_store("review-file");
    let original = head(&store);
    let binary = directory.path.join("data.bin");
    std::fs::write(&binary, b"first").unwrap();
    let batch = directory.path.join("edit.jsonl");
    std::fs::write(&batch,r#"{"op":"set","path":"/content/page","property":"data","value":{"type":"Binary","value":{"file":"data.bin"}}}"#).unwrap();
    let file = batch.to_str().unwrap();
    let plan = froe(
        &[
            "apply",
            file,
            "--dry-run",
            "--output",
            "json",
            "--show-values",
        ],
        &store,
        None,
    );
    assert!(plan.success, "{}", plan.stderr);
    assert!(plan.stdout.contains(r#""type":"Binary""#));
    assert!(!plan.stdout.contains("first") && !plan.stdout.contains("preview"));
    std::fs::write(&binary, b"other").unwrap();
    let run = froe(
        &[
            "apply",
            file,
            "--yes",
            "--expect-plan",
            plan_id(&plan.stdout),
        ],
        &store,
        None,
    );
    assert!(
        !run.success && run.stderr.contains("--expect-plan"),
        "{}",
        run.stderr
    );
    assert_eq!(original, head(&store));
}

#[test]
fn reviewed_draws_replay_under_the_lock() {
    let (directory, store) = edit_store("review-draws");
    let batch = r#"{"op":"add-node","path":"/content/new","primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#;
    let plan = froe(
        &["apply", "-", "--dry-run", "--output", "json"],
        &store,
        Some(batch),
    );
    assert!(plan.success, "{}", plan.stderr);
    let path = directory.path.join("plan.json");
    std::fs::write(&path, &plan.stdout).unwrap();
    let id = plan_id(&plan.stdout);
    let result = froe(
        &[
            "apply",
            "-",
            "--yes",
            "--output",
            "json",
            "--generated",
            path.to_str().unwrap(),
            "--expect-plan",
            id,
        ],
        &store,
        Some(batch),
    );
    assert!(result.success, "{}", result.stderr);
    assert_eq!(id, plan_id(&result.stdout));
}

#[test]
fn binary_test_and_set_use_the_same_batch_directory() {
    let (directory, store) = edit_store("review-file-test");
    std::fs::write(directory.path.join("photo.bin"), b"photo").unwrap();
    let batch = directory.path.join("changes.jsonl");
    std::fs::write(&batch, r#"{"op":"set","path":"/content/page","property":"photo","value":{"type":"Binary","value":{"file":"photo.bin"}}}
{"op":"test","path":"/content/page","property":"photo","equals":{"type":"Binary","value":{"file":"photo.bin"}}}
"#).unwrap();
    let run = froe(&["apply", batch.to_str().unwrap(), "--yes"], &store, None);
    assert!(run.success, "{}", run.stderr);
}

#[test]
fn failed_tests_limit_both_sides_and_never_print_binary_values() {
    let (_directory, store) = edit_store("test-value-privacy");
    let run = |batch: &str, show: bool| {
        let mut args = vec!["apply", "-", "--dry-run", "--silent", "--output", "json"];
        if show {
            args.push("--show-values");
        }
        let result = froe(&args, &store, Some(batch));
        assert!(!result.success && result.stdout.is_empty());
        assert!(result.stderr.contains("test failed"), "{}", result.stderr);
        assert!(result.stderr.len() < 1400);
        result.stderr
    };
    let test = r#"{"op":"test","path":"/content/page","property":"jcr:title","equals":{"type":"String","value":"other"}}"#;
    let hidden = run(test, false);
    assert!(!hidden.contains("Home") && !hidden.contains("other"));
    let shown = run(test, true);
    assert!(shown.contains("Home") && shown.contains("other"));
    let long = "sensitive".repeat(120_000);
    let batch = format!(
        r#"{{"op":"set","path":"/content/page","property":"jcr:title","value":{{"type":"String","value":"{long}"}}}}
{test}"#
    );
    for show in [false, true] {
        assert!(!run(&batch, show).contains("sensitive"));
    }
    let binary = r#"{"op":"set","path":"/content/page","property":"photo","value":{"type":"Binary","value":{"base64":"YWJj"}}}
{"op":"test","path":"/content/page","property":"photo","equals":{"type":"Binary","value":{"base64":"ZGVm"}}}"#;
    let error = run(binary, true);
    assert!(error.contains("Binary") && !error.contains("YWJj") && !error.contains("ZGVm"));
}

#[test]
fn reorders_show_final_visible_placements_in_the_preview_and_receipt() {
    let (_directory, store) = edit_store("review-order");
    let setup = r#"{"op":"add-node","path":"/content/list","primaryType":"nt:unstructured","children":{"a":{"primaryType":"nt:folder"},"b":{"primaryType":"nt:folder"},"c":{"primaryType":"nt:folder"}}}"#;
    let added = froe(&["apply", "-", "--yes"], &store, Some(setup));
    assert!(added.success, "{}", added.stderr);
    let first = r#"{"op":"order-before","path":"/content/list/c","before":"a"}"#;
    let undo = r#"{"op":"order-before","path":"/content/list/c","before":null}"#;
    let canceled = format!("{first}\n{undo}");
    let no_change = froe(
        &["apply", "-", "--dry-run", "--output", "json"],
        &store,
        Some(&canceled),
    );
    assert!(
        no_change.success && no_change.stdout.contains(r#""order_changes":[]"#),
        "{} {}",
        no_change.stdout,
        no_change.stderr
    );
    let text = froe(&["apply", "-", "--dry-run"], &store, Some(first));
    assert!(
        text.success && text.stdout.contains("reorder c before a"),
        "{} {}",
        text.stdout,
        text.stderr
    );
    let batch = format!("{canceled}\n{first}");
    for flag in ["--dry-run", "--yes"] {
        let json = froe(
            &["apply", "-", flag, "--output", "json"],
            &store,
            Some(&batch),
        );
        assert!(
            json.success
                && json.stdout.contains(
                    r#""order_changes":[{"path":"/content/list","child":"c","before":"a"}]"#
                ),
            "{} {}",
            json.stdout,
            json.stderr
        );
        assert!(!json.stdout.contains(":childOrder"));
    }
    let last = froe(
        &["apply", "-", "--dry-run", "--output", "json"],
        &store,
        Some(undo),
    );
    assert!(
        last.stdout.contains(r#""child":"c","before":null"#),
        "{}",
        last.stdout
    );
}

fn ordered_list_store(name: &str) -> (super::TestDirectory, std::path::PathBuf) {
    let (directory, store) = edit_store(name);
    let setup = r#"{"op":"add-node","path":"/content/group","primaryType":"nt:unstructured","children":{"list":{"primaryType":"nt:unstructured","children":{"a":{"primaryType":"nt:folder"},"b":{"primaryType":"nt:folder"},"c":{"primaryType":"nt:folder"}}},"other":{"primaryType":"nt:unstructured","children":{"first":{"primaryType":"nt:folder"}}}}}"#;
    let run = froe(&["apply", "-", "--yes"], &store, Some(setup));
    assert!(run.success, "{}", run.stderr);
    (directory, store)
}

#[test]
fn reordered_child_and_successor_renames_report_final_names() {
    let (_directory, store) = ordered_list_store("review-order-rename");
    let batch = r#"{"op":"order-before","path":"/content/group/list/c","before":"b"}
{"op":"rename","path":"/content/group/list/c","name":"temporary"}
{"op":"rename","path":"/content/group/list/temporary","name":"renamed"}
{"op":"rename","path":"/content/group/list/b","name":"after"}"#;
    let text = froe(&["apply", "-", "--dry-run"], &store, Some(batch));
    assert!(
        text.success && text.stdout.contains("reorder renamed before after"),
        "{} {}",
        text.stdout,
        text.stderr
    );
    for flag in ["--dry-run", "--yes"] {
        let run = froe(
            &["apply", "-", flag, "--output", "json"],
            &store,
            Some(batch),
        );
        assert!(run.success && run.stdout.contains(r#""order_changes":[{"path":"/content/group/list","child":"renamed","before":"after"}]"#), "{} {}", run.stdout, run.stderr);
    }
}

#[test]
fn reorders_follow_renamed_ancestors() {
    let (_directory, store) = ordered_list_store("review-order-ancestor");
    let batch = r#"{"op":"rename","path":"/content/group/list","name":"items"}
{"op":"order-before","path":"/content/group/items/c","before":"a"}
{"op":"rename","path":"/content/group","name":"moved"}
{"op":"rename","path":"/content/moved/items","name":"renamed"}"#;
    let text = froe(&["apply", "-", "--dry-run"], &store, Some(batch));
    assert!(
        text.success
            && text
                .stdout
                .contains("order    /content/moved/renamed\n  reorder c before a"),
        "{} {}",
        text.stdout,
        text.stderr
    );
    let json = froe(
        &["apply", "-", "--dry-run", "--output", "json"],
        &store,
        Some(batch),
    );
    assert!(
        json.success
            && json.stdout.contains(
                r#""order_changes":[{"path":"/content/moved/renamed","child":"c","before":"a"}]"#
            ),
        "{} {}",
        json.stdout,
        json.stderr
    );
}

#[test]
fn reorders_follow_a_child_moved_to_an_existing_parent() {
    let (_directory, store) = ordered_list_store("review-order-move");
    let batch = r#"{"op":"order-before","path":"/content/group/list/c","before":"a"}
{"op":"move","from":"/content/group/list/c","to":"/content/group/other/renamed"}"#;
    let json = froe(
        &["apply", "-", "--dry-run", "--output", "json"],
        &store,
        Some(batch),
    );
    assert!(json.success && json.stdout.contains(r#""order_changes":[{"path":"/content/group/other","child":"renamed","before":null}]"#), "{} {}", json.stdout, json.stderr);
}

#[test]
fn unrelated_child_reusing_removed_target_name_is_not_reported() {
    let (_directory, store) = ordered_list_store("review-order-removal");
    let batch = r#"{"op":"order-before","path":"/content/group/list/c","before":"a"}
{"op":"remove-node","path":"/content/group/list/c"}
{"op":"rename","path":"/content/group/list/b","name":"c"}"#;
    let json = froe(
        &["apply", "-", "--dry-run", "--output", "json"],
        &store,
        Some(batch),
    );
    assert!(
        json.success && json.stdout.contains(r#""order_changes":[]"#),
        "{} {}",
        json.stdout,
        json.stderr
    );
}

#[test]
fn canceled_reorders_disappear_even_when_child_and_successor_are_renamed() {
    let (_directory, store) = ordered_list_store("review-order-cancel-rename");
    let batch = r#"{"op":"order-before","path":"/content/group/list/b","before":"a"}
{"op":"rename","path":"/content/group/list/b","name":"renamed"}
{"op":"order-before","path":"/content/group/list/renamed","before":"c"}
{"op":"rename","path":"/content/group/list/c","name":"after"}"#;
    let json = froe(
        &["apply", "-", "--dry-run", "--output", "json"],
        &store,
        Some(batch),
    );
    assert!(
        json.success && json.stdout.contains(r#""order_changes":[]"#),
        "{} {}",
        json.stdout,
        json.stderr
    );
}
