//! Privilege registration (`write-registration-and-blobs.md` §4).

use super::{StagedSegments, apply, bootstrap, initial, operations, refusal, run, values};

const STORE: &str = "/jcr:system/rep:privileges";

fn register(name: &str, aggregates: &[&str]) -> String {
    let aggregates: Vec<String> = aggregates
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect();
    format!(
        r#"{{"op":"register-privilege","name":"{name}","aggregates":[{}]}}"#,
        aggregates.join(",")
    )
}

const REGISTER_EX: &str =
    r#"{"op":"register-namespace","prefix":"ex","uri":"http://example.com/ns/1.0"}"#;

#[test]
fn privileges_take_the_next_bits_and_extend_jcr_all() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            REGISTER_EX,
            &register("ex:approve", &[]),
            &register("ex:publish", &["ex:approve", "rep:readNodes", "ex:approve"]),
        ],
    );
    let approve = format!("{STORE}/ex:approve");
    assert_eq!(
        values(&staged, head, &approve, "rep:bits"),
        [(1_i64 << 21).to_string()]
    );
    assert_eq!(
        values(&staged, head, STORE, "rep:next"),
        [(1_i64 << 22).to_string()]
    );
    let publish = format!("{STORE}/ex:publish");
    assert_eq!(
        values(&staged, head, &publish, "rep:aggregates"),
        ["ex:approve", "rep:readNodes"]
    );
    assert_eq!(
        values(&staged, head, &publish, "rep:bits"),
        [((1_i64 << 21) | 1).to_string()]
    );
    let all = format!("{STORE}/jcr:all");
    assert_eq!(
        values(&staged, head, &all, "rep:aggregates"),
        ["jcr:read", "ex:approve", "ex:publish"]
    );
    assert_eq!(
        values(&staged, head, &all, "rep:bits"),
        [((1_i64 << 22) - 1).to_string()]
    );
}

#[test]
fn oak_failures_of_privilege_registration_are_mirrored() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cases = [
        (register("rep:mine", &[]), "PRIV-1"),
        (register("jcr:read", &[]), "PrivilegeManager"),
        (register("ex:single", &["jcr:read"]), "PRIV-50"),
        (
            register("ex:unknown", &["ex:a", "ex:b"]),
            "PrivilegeManager",
        ),
        (register("ex:partly", &["jcr:read", "ex:b"]), "PRIV-51"),
        (
            register("ex:same", &["rep:readNodes", "rep:readProperties"]),
            "PRIV-53",
        ),
        // `jcr:all` resolves to every non-aggregate: covering them all is
        // covering `jcr:all`.
        (
            register("ex:every", &["jcr:read", "rep:readNodes"]),
            "PRIV-53",
        ),
        (register("", &[]), "PrivilegeManager"),
    ];
    for (line, rule) in cases {
        let (found, operation, details) =
            refusal(run(&staged, head, &operations(&[REGISTER_EX, &line])));
        assert_eq!((found, operation), (rule, Some(1)), "{line}: {details}");
    }
}
