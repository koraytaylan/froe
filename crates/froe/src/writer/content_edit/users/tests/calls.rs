//! The calls on an existing authorizable (`write-user-management.md`
//! §2.6, §4).

use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::users::password::build_password_hash;

use super::{
    ADMIN_PATH, INTEROP_GROUP, SERVICE_PATH, SLINGSHOT, SLINGSHOT_PATH, apply, bootstrap, events,
    exists, initial, refusal, run, texts,
};

#[test]
fn a_password_is_hashed_with_a_fresh_salt_or_taken_as_given() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, after) = apply(
        &staged,
        head,
        &[r#"{"op":"set-password","id":"slingshot1","password":"slingshot1"}"#],
    );
    let salt = &batch
        .generated
        .iter()
        .find(|value| value.kind.name() == "salt")
        .unwrap()
        .value;
    assert_eq!(salt.len(), 16);
    assert_eq!(
        texts(&staged, after, SLINGSHOT_PATH, "rep:password"),
        [build_password_hash(SLINGSHOT, salt)]
    );
    let hash = "{SHA-256}f9b9efb34cf72c90-1000-\
                8d69f62925e0422a0d54308d09ce6916a94717b186e0540390affe94c9a3455c";
    let (_, after) = apply(
        &staged,
        after,
        &[&format!(
            r#"{{"op":"set-password","id":"slingshot1","passwordHash":"{hash}"}}"#
        )],
    );
    assert_eq!(
        texts(&staged, after, SLINGSHOT_PATH, "rep:password"),
        [hash]
    );
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"set-password","id":"froe-service","password":"x"}"#],
    ));
    assert_eq!(rule, "R-um-api");
    assert!(details.contains("UnsupportedRepositoryOperationException"));
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"set-password","id":"interop-group","password":"x"}"#],
    ));
    assert_eq!(rule, "R-um-api");
    assert!(details.contains("is not a User"), "{details}");
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"set-password","id":"nobody","password":"x"}"#],
    ));
    assert_eq!(rule, "R-um-api");
    assert!(details.contains("no such user"), "{details}");
}

#[test]
fn disabling_sets_and_removes_the_reason_but_never_for_admin() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, after) = apply(
        &staged,
        head,
        &[
            r#"{"op":"disable-user","id":"froe-service","reason":null}"#,
            r#"{"op":"disable-user","id":"slingshot1","reason":"gone"}"#,
            r#"{"op":"disable-user","id":"anonymous","reason":""}"#,
        ],
    );
    assert_eq!(
        events(&batch),
        [format!("not-disabled froe-service {SERVICE_PATH}")]
    );
    assert_eq!(
        texts(&staged, after, SLINGSHOT_PATH, "rep:disabled"),
        ["gone"]
    );
    let (_, enabled) = apply(
        &staged,
        after,
        &[r#"{"op":"disable-user","id":"slingshot1","reason":null}"#],
    );
    assert!(texts(&staged, enabled, SLINGSHOT_PATH, "rep:disabled").is_empty());
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"disable-user","id":"admin","reason":"x"}"#],
    ));
    assert_eq!(rule, "R-um-api");
    assert!(details.contains("administrator account cannot be disabled"));
}

#[test]
fn impersonation_is_granted_to_valid_principals_in_hash_set_order() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, after) = apply(
        &staged,
        head,
        &[
            r#"{"op":"grant-impersonation","id":"slingshot1","principal":"froe-service"}"#,
            r#"{"op":"grant-impersonation","id":"slingshot1","principal":"anonymous"}"#,
            r#"{"op":"grant-impersonation","id":"slingshot1","principal":"admin"}"#,
            r#"{"op":"grant-impersonation","id":"slingshot1","principal":"interop-group"}"#,
            r#"{"op":"grant-impersonation","id":"slingshot1","principal":"slingshot1"}"#,
            r#"{"op":"grant-impersonation","id":"slingshot1","principal":"nobody"}"#,
            r#"{"op":"grant-impersonation","id":"slingshot1","principal":"anonymous"}"#,
            r#"{"op":"revoke-impersonation","id":"slingshot1","principal":"nobody"}"#,
        ],
    );
    let not = |principal: &str| {
        format!("impersonation-not-granted {SLINGSHOT} {SLINGSHOT_PATH} {principal}")
    };
    assert_eq!(
        events(&batch),
        [
            not("admin"),
            not(INTEROP_GROUP),
            not(SLINGSHOT),
            not("nobody"),
            not("anonymous"),
            format!("impersonation-not-revoked {SLINGSHOT} {SLINGSHOT_PATH} nobody"),
        ]
    );
    let mut set = crate::java_hash::JavaHashSet::new();
    set.insert("froe-service".to_owned());
    set.insert("anonymous".to_owned());
    let expected: Vec<&str> = set.iter().collect();
    assert_eq!(
        texts(&staged, after, SLINGSHOT_PATH, "rep:impersonators"),
        expected
    );
    let (_, revoked) = apply(
        &staged,
        after,
        &[
            r#"{"op":"revoke-impersonation","id":"slingshot1","principal":"anonymous"}"#,
            r#"{"op":"revoke-impersonation","id":"slingshot1","principal":"froe-service"}"#,
        ],
    );
    assert!(texts(&staged, revoked, SLINGSHOT_PATH, "rep:impersonators").is_empty());
}

#[test]
fn authorizable_properties_follow_the_definitions_and_the_scope() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, after) = apply(
        &staged,
        head,
        &[
            r#"{"op":"set-authorizable-property","id":"slingshot1","property":"profile/./email","value":{"type":"String","value":"a@b"}}"#,
            r#"{"op":"set-authorizable-property","id":"slingshot1","property":"age","value":{"type":"Long","value":7}}"#,
            r#"{"op":"remove-authorizable-property","id":"slingshot1","property":"missing"}"#,
        ],
    );
    assert_eq!(
        events(&batch),
        [format!(
            "property-absent {SLINGSHOT} {SLINGSHOT_PATH} missing"
        )]
    );
    let profile = format!("{SLINGSHOT_PATH}/profile");
    assert_eq!(texts(&staged, after, &profile, "email"), ["a@b"]);
    assert_eq!(
        texts(&staged, after, &profile, "jcr:primaryType"),
        ["nt:unstructured"]
    );
    assert!(texts(&staged, after, &profile, ":childOrder").is_empty());
    assert_eq!(texts(&staged, after, SLINGSHOT_PATH, "age"), ["7"]);
    let (_, removed) = apply(
        &staged,
        after,
        &[
            r#"{"op":"remove-authorizable-property","id":"slingshot1","property":"profile/email"}"#,
            r#"{"op":"remove-authorizable-property","id":"slingshot1","property":"age"}"#,
        ],
    );
    assert!(texts(&staged, removed, &profile, "email").is_empty());
    assert!(exists(&staged, removed, &profile));
    assert!(texts(&staged, removed, SLINGSHOT_PATH, "age").is_empty());
    let cases = [
        (
            r#"{"op":"set-authorizable-property","id":"slingshot1","property":"rep:password","value":{"type":"String","value":"x"}}"#,
            "Attempt to set an protected property",
        ),
        (
            r#"{"op":"set-authorizable-property","id":"slingshot1","property":"../x","value":{"type":"String","value":"x"}}"#,
            "outside of scope",
        ),
        (
            r#"{"op":"remove-authorizable-property","id":"slingshot1","property":"jcr:createdBy"}"#,
            "isn't a modifiable authorizable property",
        ),
        (
            r#"{"op":"remove-authorizable-property","id":"slingshot1","property":"rep:principalName"}"#,
            "isn't a modifiable authorizable property",
        ),
    ];
    for (line, expected) in cases {
        let (rule, details) = refusal(run(&staged, head, &[line]));
        assert_eq!(rule, "R-um-api", "{line}");
        assert!(details.contains(expected), "{line}: {details}");
    }
}

#[test]
fn an_authorizable_is_removed_with_its_subtree_but_never_admin() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, after) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"temp","nodeName":"ttttttttttttttttttttt"}"#,
            r#"{"op":"remove-authorizable","id":"temp"}"#,
            r#"{"op":"remove-authorizable","id":"interop-group"}"#,
        ],
    );
    assert_eq!(events(&batch).len(), 3);
    assert!(!exists(
        &staged,
        after,
        "/home/users/t/ttttttttttttttttttttt"
    ));
    assert!(exists(&staged, after, "/home/users/t"));
    assert!(!exists(&staged, after, "/home/groups/i/interop-group"));
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"remove-authorizable","id":"admin"}"#],
    ));
    assert_eq!(rule, "R-um-api");
    assert!(details.contains("administrator cannot be removed"));
    // A generic removal of the admin fails `UserValidator`.
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[&format!(r#"{{"op":"remove-node","path":"{ADMIN_PATH}"}}"#)],
    ));
    assert_eq!(rule, "R-user-validator");
    assert!(details.starts_with("OakConstraint0027"), "{details}");
}
