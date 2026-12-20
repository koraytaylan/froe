//! A replay has to account for every draw, including with an empty log.

use super::{edit_store, froe};
use crate::filesystem_snapshot::directory_snapshot;

const FIRST: &str = r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#;
const SECOND: &str = r#"{"op":"add-node","path":"/content/b","primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#;

fn assert_missing_identifier(name: &str, log: &str, batch: &str, missing: &str) {
    let (directory, store) = edit_store(name);
    let plan = directory.path.join("plan.json");
    std::fs::write(&plan, log).unwrap();
    let before = directory_snapshot(&store);
    for mode in ["--dry-run", "--yes"] {
        let result = froe(
            &["apply", "-", mode, "--generated", plan.to_str().unwrap()],
            &store,
            Some(batch),
        );
        assert!(!result.success, "{mode}: {}", result.stdout);
        assert!(
            result
                .stderr
                .contains(&format!("missing identifier for {missing}/@jcr:uuid")),
            "{mode}: {}",
            result.stderr
        );
        assert_eq!(directory_snapshot(&store), before);
    }
}

#[test]
fn a_log_missing_the_second_uuid_refuses_before_publication() {
    let log = r#"{"path":"/content/a","property":"jcr:uuid","kind":"identifier","value":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"}"#;
    assert_missing_identifier(
        "edit-partial-log",
        log,
        &format!("{FIRST}\n{SECOND}"),
        "/content/b",
    );
}

#[test]
fn an_explicitly_empty_log_forbids_even_the_first_draw() {
    for log in ["", r#"{"generated":[]}"#] {
        assert_missing_identifier("edit-empty-log", log, FIRST, "/content/a");
    }
}

#[test]
fn an_empty_log_allows_an_edit_without_draws() {
    let (directory, store) = edit_store("edit-empty-generated");
    let plan = directory.path.join("plan.json");
    std::fs::write(&plan, r#"{"generated":[]}"#).unwrap();
    let result = froe(
        &[
            "remove",
            "/content/other",
            "--yes",
            "--generated",
            plan.to_str().unwrap(),
        ],
        &store,
        None,
    );
    assert!(result.success, "{}", result.stderr);
    assert!(!froe(&["get", "/content/other"], &store, None).success);
}

#[test]
fn replay_validates_transient_draws_before_writing_external_records() {
    let (directory, store) = edit_store("edit-transient-replay");
    let transient = format!("{FIRST}\n{}", r#"{"op":"remove-node","path":"/content/a"}"#);
    let (batch, data_store) = super::transient_binary_batch(&directory, &transient);
    let plan = directory.path.join("plan.json");
    let args = [
        "apply",
        batch.to_str().unwrap(),
        "--data-store",
        data_store.to_str().unwrap(),
        "--output",
        "json",
    ];
    let preview = froe(&[&args[..], &["--dry-run"]].concat(), &store, None);
    assert!(preview.success, "{}", preview.stderr);
    let generated = super::generated_array(&preview.stdout);
    assert!(generated.contains(r#""kind":"identifier""#));
    let before = directory_snapshot(&store);
    let records = directory_snapshot(&data_store);
    let replay = || {
        froe(
            &[&args[..], &["--generated", plan.to_str().unwrap(), "--yes"]].concat(),
            &store,
            None,
        )
    };
    std::fs::write(&plan, "").unwrap();
    let refused = replay();
    assert!(!refused.success);
    assert!(
        refused.stderr.contains("missing identifier"),
        "{}",
        refused.stderr
    );
    assert_eq!(directory_snapshot(&store), before);
    assert_eq!(directory_snapshot(&data_store), records);

    std::fs::write(&plan, &preview.stdout).unwrap();
    let applied = replay();
    assert!(applied.success, "{}", applied.stderr);
    assert_eq!(super::generated_array(&applied.stdout), generated);
    assert_eq!(directory_snapshot(&store), before);
    assert_ne!(directory_snapshot(&data_store), records);
}
