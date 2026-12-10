//! `UserValidator`, `CacheValidator`, `TokenValidator` and
//! `ExternalIdentityValidator` (`write-user-management.md` §5).
//!
//! Most shapes cannot be written through the session — the items are
//! protected — so each case grafts a written node over the bootstrapped
//! store and runs the validators over that diff; the shapes the session
//! can reach run through the pipeline.

use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::content_edit::system::content_root;
use crate::writer::content_edit::users::content_identifier;
use crate::writer::content_edit::users::validators::validate;

use super::{
    SLINGSHOT, SLINGSHOT_PATH, apply, authorizable, bootstrap, grafted, initial, refusal, run,
};

/// The code the validators fail with when `node` is put at `parent/name`
/// over `head`, or `None` when they accept.
fn code_over(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    parent: &str,
    name: &str,
    node: &Node,
) -> Option<String> {
    let after = grafted(staged, head, parent, name, node);
    match validate(
        content_root(staged, head).unwrap(),
        content_root(staged, after).unwrap(),
    ) {
        Ok(()) => None,
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => {
            assert_eq!(rule, "R-user-validator");
            Some(details[..17].to_owned())
        }
        Err(other) => panic!("unexpected error {other}"),
    }
}

fn code(parent: &str, name: &str, node: &Node) -> Option<String> {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    code_over(&staged, head, parent, name, node)
}

fn constraint(code: u32) -> String {
    format!("OakConstraint{code:04}")
}

/// The committed `slingshot1`, as [`super::initial`] writes it.
fn slingshot() -> Node {
    authorizable("rep:User", SLINGSHOT, SLINGSHOT).string(
        "rep:password",
        "{SHA-256}f9b9efb34cf72c90-1000-\
         8d69f62925e0422a0d54308d09ce6916a94717b186e0540390affe94c9a3455c",
    )
}

#[test]
fn added_authorizables_are_validated() {
    let user = |id: &str| authorizable("rep:User", id, id);
    assert_eq!(code("/home/users/s", "u", &user("u")), None);
    let without_principal = Node::typed("rep:User")
        .string("rep:authorizableId", "u")
        .string("jcr:uuid", &content_identifier("u"));
    assert_eq!(
        code("/home/users/s", "u", &without_principal),
        Some(constraint(26))
    );
    assert_eq!(code("/content", "u", &user("u")), Some(constraint(28)));
    assert_eq!(code("/home", "users2", &user("u")), Some(constraint(28)));
    assert_eq!(
        code(
            "/home/users",
            "plain",
            &Node::typed("nt:unstructured").child("u", user("u"))
        ),
        Some(constraint(29))
    );
    let system = |id: &str| authorizable("rep:SystemUser", id, id);
    assert_eq!(
        code("/home/users/s", "svc", &system("svc")),
        Some(constraint(28))
    );
    assert_eq!(code("/home/users/system", "svc", &system("svc")), None);
    assert_eq!(
        code(
            "/home/users/system",
            "svc",
            &system("svc").string("rep:password", "x")
        ),
        Some(constraint(32))
    );
    assert_eq!(
        code(
            "/home/users/system",
            "svc",
            &system("svc").child("rep:pwd", Node::typed("rep:Password"))
        ),
        Some(constraint(33))
    );
    assert_eq!(
        code(
            "/home/users/s",
            "u",
            &user("u").string("jcr:uuid", &content_identifier("v"))
        ),
        Some(constraint(21))
    );
    let admin = Node::typed("rep:User")
        .string("rep:authorizableId", "admin")
        .string("jcr:uuid", &content_identifier("admin"))
        .string("rep:principalName", "admin2")
        .string("rep:disabled", "x");
    assert_eq!(code("/home/users/s", "x", &admin), Some(constraint(20)));
}

#[test]
fn changed_and_removed_authorizable_properties_are_validated() {
    let at = |node: &Node| code("/home/users/s", SLINGSHOT, node);
    assert_eq!(at(&slingshot()), None);
    assert_eq!(
        at(&slingshot().string("rep:principalName", "x")),
        Some(constraint(22))
    );
    assert_eq!(
        at(&slingshot().string("rep:authorizableId", "x")),
        Some(constraint(22))
    );
    assert_eq!(
        at(&slingshot().string("jcr:uuid", "x")),
        Some(constraint(23))
    );
    assert_eq!(
        at(&slingshot().string("rep:password", "plain")),
        Some(constraint(24))
    );
    for known in [
        "{MD5}abc",
        "{sha-256}abc",
        "{SHA512/256}abc",
        "{OID.2.16.840.1.101.3.4.2.1}abc",
        "{PBKDF2WithHmacSHA512/224}abc",
    ] {
        assert_eq!(
            at(&slingshot().string("rep:password", known)),
            None,
            "{known}"
        );
    }
    for plain in [
        "{SHA-256}",
        "{SHAKE128}abc",
        "{pbkdf2WithHmacSHA1}abc",
        "{PBKDF2WithHmacMD5}abc",
        "}{SHA-256}abc",
    ] {
        assert_eq!(
            at(&slingshot().string("rep:password", plain)),
            Some(constraint(24)),
            "{plain}"
        );
    }
    let without_password = authorizable("rep:User", SLINGSHOT, SLINGSHOT);
    assert_eq!(at(&without_password), Some(constraint(25)));
}

#[test]
fn the_admin_cannot_be_removed_even_in_a_folder() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"remove-node","path":"/home/users/a"}"#],
    ));
    assert_eq!(rule, "R-user-validator");
    assert!(details.starts_with("OakConstraint0027"), "{details}");
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"move","from":"/home/users/a/admin","to":"/home/users/a/root"}"#],
    ));
    assert_eq!(rule, "R-user-validator");
    assert!(details.starts_with("OakConstraint0027"), "{details}");
    // Another user goes, and so does a folder without the admin.
    apply(
        &staged,
        head,
        &[r#"{"op":"remove-node","path":"/home/users/s"}"#],
    );
}

#[test]
fn the_cache_is_only_removed() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cache = Node::typed("rep:Cache").prop("rep:expiration", PropertyType::Long, "1");
    assert_eq!(
        code_over(&staged, head, SLINGSHOT_PATH, "rep:cache", &cache),
        Some(constraint(34))
    );
    assert_eq!(
        code_over(&staged, head, "/content", "other", &cache),
        Some(constraint(34))
    );
    let with_cache = grafted(&staged, head, SLINGSHOT_PATH, "rep:cache", &cache);
    let changed = Node::typed("rep:Cache").prop("rep:expiration", PropertyType::Long, "2");
    assert_eq!(
        code_over(&staged, with_cache, SLINGSHOT_PATH, "rep:cache", &changed),
        Some(constraint(34))
    );
    apply(
        &staged,
        with_cache,
        &[&format!(
            r#"{{"op":"remove-node","path":"{SLINGSHOT_PATH}/rep:cache"}}"#
        )],
    );
}

#[test]
fn tokens_are_the_token_provider_s() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let tokens = || Node::typed("rep:Unstructured");
    let token = |key: &str| {
        Node::typed("rep:Token").string("rep:token.key", key).prop(
            "rep:token.exp",
            PropertyType::Date,
            "2027-01-01T00:00:00.000Z",
        )
    };
    assert_eq!(
        code_over(&staged, head, SLINGSHOT_PATH, ".tokens", &tokens()),
        None
    );
    assert_eq!(
        code_over(&staged, head, "/content", ".tokens", &tokens()),
        Some(constraint(64))
    );
    assert_eq!(
        code_over(
            &staged,
            head,
            "/home/users/system/froe/froe-service",
            ".tokens",
            &tokens()
        ),
        Some(constraint(68))
    );
    assert_eq!(
        code_over(
            &staged,
            head,
            SLINGSHOT_PATH,
            ".tokens",
            &tokens().child("t", token("k"))
        ),
        Some(constraint(63))
    );
    let with_token = grafted(
        &staged,
        head,
        SLINGSHOT_PATH,
        ".tokens",
        &tokens().child("t", token("k")),
    );
    let tokens_path = format!("{SLINGSHOT_PATH}/.tokens");
    assert_eq!(
        code_over(&staged, with_token, &tokens_path, "t", &token("other")),
        Some(constraint(63)),
        "a changed token node"
    );
    assert_eq!(
        code_over(
            &staged,
            with_token,
            SLINGSHOT_PATH,
            ".tokens",
            &Node::typed("nt:unstructured").child("t", token("k"))
        ),
        Some(constraint(69))
    );
    // `childNodeChanged` sees the token type after and fails first (63);
    // the primary type's own check (62) is left for the root.
    let content = grafted(
        &staged,
        head,
        "/content",
        "x",
        &Node::typed("nt:unstructured"),
    );
    assert_eq!(
        code_over(&staged, content, "/content", "x", &Node::typed("rep:Token")),
        Some(constraint(63))
    );
    let keyed = grafted(
        &staged,
        head,
        "/content",
        "x",
        &Node::typed("nt:unstructured").string("rep:token.key", "a"),
    );
    assert_eq!(
        code_over(
            &staged,
            keyed,
            "/content",
            "x",
            &Node::typed("nt:unstructured").string("rep:token.key", "b")
        ),
        Some(constraint(61))
    );
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[
            r#"{"op":"set","path":"/content","property":"rep:token.exp","value":{"type":"String","value":"v"}}"#,
        ],
    ));
    assert_eq!(rule, "R-user-validator");
    assert!(details.starts_with("OakConstraint0063"), "{details}");
}

#[test]
fn external_identities_are_protected() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let set = |property: &str, value: &str| {
        format!(r#"{{"op":"set","path":"/content","property":"{property}","value":{value}}}"#)
    };
    let string = r#"{"type":"String","value":"v"}"#;
    for (line, expected) in [
        (set("rep:externalPrincipalNames", string), "OakConstraint0070"),
        (set("rep:externalId", string), "OakConstraint0074"),
        (
            r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured","properties":{"rep:externalId":{"type":"Long","value":1}}}"#.to_owned(),
            "OakConstraint0075",
        ),
    ] {
        let (rule, details) = refusal(run(&staged, head, &[&line]));
        assert_eq!(rule, "R-user-validator", "{line}");
        assert!(details.starts_with(expected), "{line}: {details}");
    }
    apply(
        &staged,
        head,
        &[
            r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured","properties":{"rep:externalId":{"type":"String","value":"x;idp"}}}"#,
        ],
    );
    let both = grafted(
        &staged,
        head,
        "/content",
        "x",
        &Node::typed("nt:unstructured")
            .string("rep:externalId", "x;idp")
            .names("rep:externalPrincipalNames", &["p"]),
    );
    let (_, details) = refusal(run(
        &staged,
        both,
        &[r#"{"op":"remove-property","path":"/content/x","property":"rep:externalId"}"#],
    ));
    assert!(details.starts_with("OakConstraint0073"), "{details}");
    let (_, details) = refusal(run(
        &staged,
        both,
        &[r#"{"op":"move","from":"/content/x","to":"/content/y"}"#],
    ));
    assert!(details.starts_with("OakConstraint0070"), "{details}");
    apply(
        &staged,
        both,
        &[r#"{"op":"remove-node","path":"/content/x"}"#],
    );
}

#[test]
fn generic_operations_meet_the_session_protection_and_the_validators() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    for line in [
        format!(
            r#"{{"op":"set","path":"{SLINGSHOT_PATH}","property":"rep:principalName","value":{{"type":"String","value":"x"}}}}"#
        ),
        format!(
            r#"{{"op":"remove-property","path":"{SLINGSHOT_PATH}","property":"rep:password"}}"#
        ),
    ] {
        let (rule, details) = refusal(run(&staged, head, &[&line]));
        assert_eq!(rule, "Session", "{line}: {details}");
    }
    // A user added as a plain node has no principal, which `TypeEditor`
    // (mandatory) fails before `UserValidator` (26) runs.
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"add-node","path":"/home/users/s/plain","primaryType":"rep:User"}"#],
    ));
    assert_eq!(rule, "TypeEditor");
    assert!(details.contains("rep:principalName"), "{details}");
    // An unprotected property of a user is ordinary content.
    apply(
        &staged,
        head,
        &[&format!(
            r#"{{"op":"set","path":"{SLINGSHOT_PATH}","property":"nickname","value":{{"type":"String","value":"s"}}}}"#
        )],
    );
}

/// A copied user keeps its principal name under a fresh `jcr:uuid`:
/// `IndexUpdate` (the unique `principalName` index) runs before the
/// security validators (`write-content-edits.md` §1.6), so the image
/// refuses with `OakConstraint0030`, not `UserValidator`'s 21 (interop case
/// `U-refused-copy`).
#[test]
fn a_copied_user_meets_the_unique_index_before_the_validator() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[&format!(
            r#"{{"op":"copy","from":"{SLINGSHOT_PATH}","to":"/home/users/froe-copied"}}"#
        )],
    ));
    assert_eq!(rule, "IndexUpdate", "{details}");
    assert!(
        details.contains("constraint 30") && details.contains("rep:principalName"),
        "{details}"
    );
}
