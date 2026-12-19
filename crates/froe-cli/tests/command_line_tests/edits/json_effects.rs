use super::{edit_store, froe};

#[test]
fn edit_json_describes_effects_without_temporary_record_ids() {
    let (_directory, store) = edit_store("edit-json-effects");
    let run = |value, flag| {
        let result = froe(
            &[
                "set",
                "/content/page",
                "jcr:title",
                value,
                flag,
                "--output",
                "json",
            ],
            &store,
            None,
        );
        assert!(result.success, "{}", result.stderr);
        assert!(result.stdout.contains(r#""planned_head":null"#));
        result.stdout
    };
    let preview = run("Changed", "--dry-run");
    assert_eq!(preview, run("Changed", "--dry-run"));
    let changes = r#""would_change":true,"would_write_storage":true"#;
    assert!(preview.contains(changes));
    assert!(run("Changed", "--yes").contains(changes));
    for flag in ["--dry-run", "--yes"] {
        let unchanged = run("Changed", flag);
        assert!(unchanged.contains(r#""would_change":false,"would_write_storage":false"#));
    }
}
