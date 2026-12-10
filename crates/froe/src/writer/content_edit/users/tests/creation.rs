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
            // Unmapped, the path reaches `root.getTree`, whose
            // `getChildNode("")` fails `checkValidName`.
            r#"{"op":"create-system-user","id":"x","intermediatePath":"system//b"}"#,
            "R-um-api",
            "IllegalArgumentException: Invalid name: ",
        ),
        (
            r#"{"op":"create-user","id":"x","intermediatePath":"../../../../x"}"#,
            "R-um-api",
            "IllegalStateException: root tree does not have a parent",
        ),
        (
            r#"{"op":"create-user","id":"x","intermediatePath":"[not-a-uuid]"}"#,
            "R-um-api",
            "IllegalArgumentException: Not a valid identifier 'not-a-uuid'",
        ),
        (
            // A cut inside a character among several children fails the
            // commit as Oak's does (`a_cut_inside_a_character_\u2026`).
            r#"{"op":"create-user","id":"x","intermediatePath":"/home/users\ud83d\ude00x"}"#,
            "TypeEditor",
            "constraint 21",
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

#[test]
fn create_user_and_group_map_the_intermediate_path_as_the_session_does() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, head) = apply(
        &staged,
        head,
        &[
            // `getOakPath` of a path that does not parse is `null`: the
            // default structure.
            r#"{"op":"create-user","id":"a","intermediatePath":"x//y","nodeName":"aaaaaaaaaaaaaaaaaaaaa"}"#,
            // An expanded name is mapped to its prefix.
            r#"{"op":"create-user","id":"b","intermediatePath":"{http://www.jcp.org/jcr/1.0}team","nodeName":"bbbbbbbbbbbbbbbbbbbbb"}"#,
            // A trailing `/` adds no element.
            r#"{"op":"create-system-user","id":"c","intermediatePath":"system/","nodeName":"ccccccccccccccccccccc"}"#,
        ],
    );
    let paths: Vec<&str> = batch.users.iter().map(|user| user.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/home/users/a/aaaaaaaaaaaaaaaaaaaaa",
            "/home/users/jcr:team/bbbbbbbbbbbbbbbbbbbbb",
            "/home/users/system/ccccccccccccccccccccc",
        ]
    );
    // An identifier path resolves through `IdentifierManager`; one that
    // resolves to nothing is `null` again.
    let (batch, _) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-group","id":"g","intermediatePath":"[/home/groups/missing]","nodeName":"ggggggggggggggggggggg"}"#,
            r#"{"op":"create-user","id":"d","intermediatePath":"[/home/users/jcr:team]","nodeName":"ddddddddddddddddddddd"}"#,
        ],
    );
    let paths: Vec<&str> = batch.users.iter().map(|user| user.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/home/groups/g/ggggggggggggggggggggg",
            "/home/users/jcr:team/ddddddddddddddddddddd",
        ]
    );
}

/// Stages `lines` over `head` reusing `pinned`.
pub(super) fn replay(
    staged: &StagedSegments<'_>,
    head: crate::segment::record::RecordIdentifier,
    lines: &[&str],
    pinned: &[crate::writer::content_edit::session::values::GeneratedValue],
) -> crate::writer::content_edit::problem::EditResult<crate::writer::content_edit::StagedBatch> {
    crate::writer::content_edit::pipeline::stage(
        staged,
        head,
        &crate::writer::content_edit::fixture::operations(lines),
        crate::writer::content_edit::pipeline::NewBinaries::Segments,
        &crate::writer::content_edit::session::values::SessionValues::default().with_pins(pinned),
        false,
        &mut || {
            Ok(crate::writer::record_writer::RecordWriter::new(
                staged.sink(),
                crate::writer::content_edit::fixture::GENERATION,
            ))
        },
    )
}

/// A replay reuses the node name, the salt, the times and the identifiers
/// a creation drew, so the user lands at the same path with the same
/// hash; a node name pinned for another path, a derived identifier pinned
/// to another value, or a value the batch never generates refuses it.
#[test]
fn a_replay_creates_the_same_authorizable() {
    use crate::writer::content_edit::problem::{EditError, EditProblem};

    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let lines = [r#"{"op":"create-user","id":"Bob","password":"secret"}"#];
    let (first, first_head) = apply(&staged, head, &lines);
    let path = first.users[0].path.clone();
    for kind in [GeneratedKind::NodeName, GeneratedKind::Salt] {
        assert!(first.generated.iter().any(|value| value.kind == kind));
    }
    let again = replay(&staged, head, &lines, &first.generated).unwrap();
    assert_eq!(again.generated, first.generated);
    let again_head = again.head_after.unwrap();
    assert_eq!(again.users[0].path, path);
    assert_eq!(
        texts(&staged, again_head, &path, "rep:password"),
        texts(&staged, first_head, &path, "rep:password")
    );

    let pinned_value = |change: &dyn Fn(&mut crate::writer::content_edit::GeneratedValue)| {
        let mut pinned = first.generated.clone();
        pinned.iter_mut().for_each(change);
        match replay(&staged, head, &lines, &pinned) {
            Err(EditError::Refused {
                problem: EditProblem::PinnedValue { details, .. },
                ..
            }) => details,
            Err(other) => panic!("expected a pinned-value refusal, got {other}"),
            Ok(_) => panic!("the replay was accepted"),
        }
    };
    let elsewhere = pinned_value(&|value| {
        if value.kind == GeneratedKind::NodeName {
            value.path = crate::writer::content_edit::fixture::path("/home/users/x/elsewhere");
        }
    });
    assert!(elsewhere.contains("was generated for"), "{elsewhere}");
    let derived = pinned_value(&|value| {
        if value.kind == GeneratedKind::Identifier {
            value.value = "00000000-0000-4000-8000-000000000000".to_owned();
        }
    });
    assert!(derived.contains("derived from the batch"), "{derived}");
    let mut extra = first.generated.clone();
    let mut unused = extra[0].clone();
    unused.path = crate::writer::content_edit::fixture::path("/content");
    extra.push(unused);
    match replay(&staged, head, &lines, &extra) {
        Err(EditError::Refused {
            problem: EditProblem::PinnedValue { details, .. },
            ..
        }) => assert!(details.contains("generates no"), "{details}"),
        other => panic!("expected a pinned-value refusal, got {other:?}"),
    }
}
