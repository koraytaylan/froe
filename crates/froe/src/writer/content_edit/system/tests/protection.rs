//! What a session may edit under `/jcr:system` (§1.4) and the place of
//! registrations in a batch (§5).

use super::{StagedSegments, apply, bootstrap, initial, node, operations, refusal, run, values};

#[test]
fn protected_subtrees_and_the_permission_store_are_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cases = [
        (
            r#"{"op":"set","path":"/jcr:system/jcr:nodeTypes/nt:folder","property":"x","value":{"type":"String","value":"y"}}"#,
            "R-system-protected",
        ),
        (
            r#"{"op":"add-node","path":"/jcr:system/rep:privileges/x","primaryType":"rep:Privilege"}"#,
            "R-system-protected",
        ),
        (
            r#"{"op":"remove-node","path":"/jcr:system/jcr:versionStorage"}"#,
            "R-system-protected",
        ),
        (
            r#"{"op":"move","from":"/content","to":"/jcr:system/jcr:versionStorage/content"}"#,
            "R-system-protected",
        ),
        // The image's session fails first: `rep:PermissionStore` has no
        // definition for `x` (`ConstraintViolationException`).
        (
            r#"{"op":"set","path":"/jcr:system/rep:permissionStore","property":"x","value":{"type":"String","value":"y"}}"#,
            "Session",
        ),
    ];
    for (line, rule) in cases {
        let (found, operation, details) = refusal(run(&staged, head, &operations(&[line])));
        assert_eq!((found, operation), (rule, Some(0)), "{line}: {details}");
    }
    // The session removes the store itself (`rep:system`'s residual child
    // definition is not protected); `PermissionStoreValidator` fails the
    // commit, as in the image.
    let (found, _, details) = refusal(run(
        &staged,
        head,
        &operations(&[r#"{"op":"remove-node","path":"/jcr:system/rep:permissionStore"}"#]),
    ));
    assert_eq!(found, "R-permission-store", "{details}");
}

#[test]
fn unprotected_system_items_are_edited_as_content() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            r#"{"op":"set-mixins","path":"/jcr:system","mixins":["mix:title"]}"#,
            r#"{"op":"set","path":"/jcr:system","property":"jcr:title","value":{"type":"String","value":"System"}}"#,
            r#"{"op":"add-node","path":"/jcr:system/extra","primaryType":"nt:unstructured"}"#,
            r#"{"op":"add-node","path":"/jcr:system/jcr:configurations","primaryType":"nt:unstructured"}"#,
            r#"{"op":"order-before","path":"/jcr:system/extra","before":"jcr:nodeTypes"}"#,
        ],
    );
    assert_eq!(
        values(&staged, head, "/jcr:system", "jcr:title"),
        ["System"]
    );
    assert!(node(&staged, head, "/jcr:system/extra").is_some());
    assert!(node(&staged, head, "/jcr:system/jcr:configurations").is_some());
}

#[test]
fn a_registration_after_a_content_operation_commits_after_the_saved_content() {
    // A registration is a save boundary: the content before it is saved,
    // then the registry commits on its own — so even a privilege, which
    // Oak's manager refuses while the session has pending changes, is
    // registered, the session having none left.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            r#"{"op":"test","path":"/content","exists":true}"#,
            r#"{"op":"register-namespace","prefix":"ex","uri":"http://example.com/ns/1.0"}"#,
            r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured"}"#,
            r#"{"op":"register-namespace","prefix":"ey","uri":"http://example.com/ns/2.0"}"#,
            r#"{"op":"add-node","path":"/content/ey:b","primaryType":"nt:unstructured"}"#,
            r#"{"op":"register-privilege","name":"ex:approve","abstract":false,"aggregates":[]}"#,
        ],
    );
    assert!(node(&staged, head, "/content/a").is_some());
    assert!(node(&staged, head, "/content/ey:b").is_some());
    assert_eq!(
        values(&staged, head, "/jcr:system/rep:namespaces", "ey"),
        ["http://example.com/ns/2.0"]
    );
    assert!(node(&staged, head, "/jcr:system/rep:privileges/ex:approve").is_some());
}

#[test]
fn content_using_a_prefix_before_its_registration_fails_as_oak_does() {
    // Saved before the registration, the node's prefix is not yet
    // registered: NameValidator fails that save.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let batch = run(
        &staged,
        head,
        &operations(&[
            r#"{"op":"add-node","path":"/content/ez:a","primaryType":"nt:unstructured"}"#,
            r#"{"op":"register-namespace","prefix":"ez","uri":"http://example.com/ns/3.0"}"#,
        ]),
    );
    let (rule, operation, details) = refusal(batch);
    assert_eq!(rule, "NameValidator", "{details}");
    assert!(operation.is_none() && details.contains("ez:a"), "{details}");
}

#[test]
fn a_copy_out_of_the_permission_store_is_a_copy_like_any_other() {
    // `PermissionStoreValidator` fails changes below the store only: a
    // copy out of it changes the destination, which Oak's copy and commit
    // treat as any content.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"copy","from":"/jcr:system/rep:permissionStore","to":"/content/store"}"#],
    );
    assert_eq!(
        values(&staged, head, "/content/store", "rep:accessControlledPath"),
        ["x"]
    );
    assert_eq!(
        values(
            &staged,
            head,
            "/jcr:system/rep:permissionStore",
            "rep:accessControlledPath"
        ),
        ["x"]
    );
}

#[test]
fn content_below_a_protected_child_the_session_adds_is_refused_at_the_commit() {
    // The operation's own paths pass the session check: `/jcr:system` is
    // not protected and `jcr:activities` is added itself (§1.2). Its child
    // is below a protected child, which only the commit's check sees.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let line = r#"{"op":"add-node","path":"/jcr:system/jcr:activities","primaryType":"nt:unstructured","children":{"a":{"primaryType":"nt:unstructured"}}}"#;
    let (rule, operation, details) = refusal(run(&staged, head, &operations(&[line])));
    assert_eq!(rule, "R-system-protected", "{details}");
    assert_eq!(operation, None, "{details}");
}

#[test]
fn every_change_at_or_below_the_permission_store_is_refused_at_the_commit() {
    // No session operation reaches this check: each one naming the store
    // is refused by its own paths first. The commit's check is the
    // backstop for a write the operation checks do not name.
    use crate::writer::content_edit::model::ContentPath;
    use crate::writer::content_edit::system::check_changed_node;
    for path in [
        "/jcr:system/rep:permissionStore",
        "/jcr:system/rep:permissionStore/default/x",
    ] {
        let path = ContentPath::parse(path).unwrap();
        for (existed, registration) in [(false, false), (true, false), (true, true)] {
            let error = check_changed_node(&path, existed, registration)
                .expect_err("a change in the permission store passed the commit's check");
            assert!(error.to_string().contains("R-permission-store"), "{error}");
        }
    }
}
