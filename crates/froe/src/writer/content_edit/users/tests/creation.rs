//! `create-user`, `create-system-user` and `create-group`
//! (`write-user-management.md` §2).

use crate::writer::content_edit::model::is_random_node_name;
use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::session::values::GeneratedKind;
use crate::writer::content_edit::users::content_identifier;

use super::{SLINGSHOT, apply, bootstrap, children, events, exists, initial, refusal, run, texts};

#[test]
fn a_user_is_created_with_the_content_identifier_a_hash_and_its_entry() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, head) = apply(
        &staged,
        head,
        &[r#"{"op":"create-user","id":"Bob","password":"secret"}"#],
    );
    let created = &batch.users[0];
    assert_eq!(created.kind.name(), "created");
    assert_eq!(created.detail.as_deref(), Some("user"));
    let path = created.path.clone();
    let name = path.rsplit('/').next().unwrap();
    assert!(is_random_node_name(name), "{name}");
    // The default structure: one folder, the name's first character.
    assert_eq!(path, format!("/home/users/{}/{name}", &name[..1]));
    assert_eq!(texts(&staged, head, &path, "jcr:primaryType"), ["rep:User"]);
    assert_eq!(texts(&staged, head, &path, "rep:authorizableId"), ["Bob"]);
    assert_eq!(texts(&staged, head, &path, "rep:principalName"), ["Bob"]);
    assert_eq!(
        texts(&staged, head, &path, "jcr:uuid"),
        [content_identifier("bob")]
    );
    assert_eq!(texts(&staged, head, &path, "jcr:createdBy"), ["admin"]);
    let password = texts(&staged, head, &path, "rep:password");
    assert!(password[0].starts_with("{SHA-256}"), "{password:?}");
    let salt = batch
        .generated
        .iter()
        .find(|value| value.kind == GeneratedKind::Salt)
        .unwrap();
    assert_eq!(
        password[0],
        crate::writer::content_edit::users::password::build_password_hash("secret", &salt.value)
    );
    assert!(
        batch
            .generated
            .iter()
            .any(|value| value.kind == GeneratedKind::NodeName
                && value.value == name
                && value.property.is_empty())
    );
    // AccessControlAction: jcr:all for the user's own principal.
    let entries = children(&staged, head, &format!("{path}/rep:policy"));
    assert_eq!(entries, ["allow"]);
    assert_eq!(
        texts(
            &staged,
            head,
            &format!("{path}/rep:policy/allow"),
            "rep:privileges"
        ),
        ["jcr:all"]
    );
    assert!(
        batch
            .permissions
            .iter()
            .any(|change| change.principal == "Bob")
    );
    // The unique indexes hold the new values.
    let key = crate::index::property::key_encoding::encode_key(&content_identifier("bob"));
    let storage =
        crate::writer::content_edit::system::tests::node(&staged, head, "/oak:index/uuid")
            .unwrap()
            .child_node(":index")
            .unwrap()
            .unwrap();
    assert!(storage.child_node(&key).unwrap().is_some());
}

#[test]
fn pinned_values_replace_the_drawn_ones() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, head) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"pinned","principal":"Pinned Person","nodeName":"abcdefghijklmnopqrstu","created":"2026-02-03T04:05:06.007+01:00","createdBy":"sling","passwordHash":"{SHA-256}0011223344556677-1000-8d69f62925e0422a0d54308d09ce6916a94717b186e0540390affe94c9a3455c"}"#,
        ],
    );
    let path = "/home/users/a/abcdefghijklmnopqrstu";
    assert_eq!(batch.users[0].path, path);
    assert_eq!(
        texts(&staged, head, path, "jcr:created"),
        ["2026-02-03T04:05:06.007+01:00"]
    );
    assert_eq!(texts(&staged, head, path, "jcr:createdBy"), ["sling"]);
    assert_eq!(
        texts(&staged, head, path, "rep:principalName"),
        ["Pinned Person"]
    );
    assert!(texts(&staged, head, path, "rep:password")[0].starts_with("{SHA-256}0011223344556677"));
    assert!(
        !batch
            .generated
            .iter()
            .any(|value| matches!(value.kind, GeneratedKind::NodeName | GeneratedKind::Salt))
    );
}

#[test]
fn a_group_gets_read_and_a_system_user_no_entry() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, head) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-group","id":"editors","nodeName":"Editors00000000000000"}"#,
            r#"{"op":"create-system-user","id":"svc","nodeName":"svcsvcsvcsvcsvcsvcsvc"}"#,
            r#"{"op":"create-system-user","id":"svc2","intermediatePath":"system/sling","nodeName":"svc2svc2svc2svc2svc2s"}"#,
        ],
    );
    assert_eq!(
        events(&batch),
        [
            "created editors /home/groups/E/Editors00000000000000 group",
            "created svc /home/users/system/svcsvcsvcsvcsvcsvcsvc system-user",
            "created svc2 /home/users/system/sling/svc2svc2svc2svc2svc2s system-user",
        ]
    );
    let group = "/home/groups/E/Editors00000000000000";
    assert_eq!(
        texts(
            &staged,
            head,
            &format!("{group}/rep:policy/allow"),
            "rep:privileges"
        ),
        ["jcr:read"]
    );
    assert!(!exists(
        &staged,
        head,
        "/home/users/system/svcsvcsvcsvcsvcsvcsvc/rep:policy"
    ));
    assert_eq!(
        texts(&staged, head, "/home/users/system/sling", "jcr:primaryType"),
        ["rep:AuthorizableFolder"]
    );
}

#[test]
fn a_colliding_name_is_suffixed_and_a_colliding_folder_entered() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, _) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"one","nodeName":"ccccccccccccccccccccc"}"#,
            r#"{"op":"create-user","id":"two","nodeName":"ccccccccccccccccccccc"}"#,
            r#"{"op":"create-user","id":"three","intermediatePath":"f/fffffffffffffffffffff","nodeName":"zzzzzzzzzzzzzzzzzzzzz"}"#,
            r#"{"op":"create-user","id":"four","nodeName":"fffffffffffffffffffff"}"#,
        ],
    );
    // A user of the name exists: the smallest free suffix. A folder of the
    // name exists: the creation goes into it.
    assert_eq!(
        events(&batch),
        [
            "created one /home/users/c/ccccccccccccccccccccc user",
            "created two /home/users/c/ccccccccccccccccccccc1 user",
            "created three /home/users/f/fffffffffffffffffffff/zzzzzzzzzzzzzzzzzzzzz user",
            "created four /home/users/f/fffffffffffffffffffff/fffffffffffffffffffff user",
        ]
    );
}

#[test]
fn identifiers_and_principals_are_unique() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"create-user","id":"SlingShot1"}"#],
    ));
    assert_eq!(rule, "R-um-api");
    assert!(details.contains("AuthorizableExistsException"), "{details}");
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"create-group","id":"other","principal":"slingshot1"}"#],
    ));
    assert_eq!(rule, "R-um-api");
    assert!(details.contains("already exists"), "{details}");
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"create-user","id":"x","principal":"everyone"}"#],
    ));
    assert_eq!(rule, "R-um-api");
    assert!(details.contains("reserved group principal"), "{details}");
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"twice"}"#,
            r#"{"op":"create-group","id":"TWICE"}"#,
        ],
    ));
    assert_eq!(rule, "R-um-duplicate");
    assert!(details.starts_with("OakConstraint0030"), "{details}");
    // The created user is found by its ID within the batch.
    let (batch, _) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"fresh"}"#,
            r#"{"op":"disable-user","id":"fresh","reason":"r"}"#,
        ],
    );
    assert_eq!(batch.users.len(), 1);
    let _ = SLINGSHOT;
}

#[test]
fn paths_outside_the_roots_are_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cases = [
        (
            r#"{"op":"create-user","id":"x","intermediatePath":"/content/x"}"#,
            "R-um-api",
            "outside of the configured root",
        ),
        (
            r#"{"op":"create-system-user","id":"x","intermediatePath":"services"}"#,
            "R-um-api",
            "System users must be located",
        ),
        (
            r#"{"op":"create-user","id":"x","intermediatePath":"a//b"}"#,
            "R-um-path",
            "PathUtils",
        ),
        (
            r#"{"op":"create-user","id":"x","intermediatePath":"../../content"}"#,
            "R-user-validator",
            "OakConstraint0028",
        ),
    ];
    for (line, expected_rule, expected) in cases {
        let (rule, details) = refusal(run(&staged, head, &[line]));
        assert_eq!(rule, expected_rule, "{line}: {details}");
        assert!(details.contains(expected), "{line}: {details}");
    }
    // An absolute path in the root, and a relative one, are folders.
    let (batch, head) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"y","intermediatePath":"/home/users/team/a","nodeName":"yyyyyyyyyyyyyyyyyyyyy"}"#,
        ],
    );
    assert_eq!(
        batch.users[0].path,
        "/home/users/team/a/yyyyyyyyyyyyyyyyyyyyy"
    );
    assert_eq!(
        texts(&staged, head, "/home/users/team", "jcr:primaryType"),
        ["rep:AuthorizableFolder"]
    );
}
